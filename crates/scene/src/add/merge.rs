//! One document and the layers that change it, in their order.
use super::text::{self, TEXT};
use super::{budget, target};
use crate::WARNING;
use crate::file::Kind;
use agentengine_core::{Fault, Result};
use agentengine_reflect::Value;
use std::collections::{BTreeMap, BTreeSet};

/// More hints than this say nothing new.
const HINTS: usize = 256;

/// A TOML or JSON document built in layer order. Also used for the game's tuning tables.
pub struct Overlay {
    path: String,
    /// The last whole text, and how long that of the game is.
    text: Option<String>,
    own: usize,
    /// The same with additions. Only [`finish`](Self::finish) writes it.
    data: Option<Value>,
    by: Written,
    warnings: Vec<Fault>,
    /// Names already removed from the document itself. The scene builder must still remove
    /// them, in case an included scene or a prefab has the same name.
    cleared: Cleared,
}

/// By the keys of the table that has the `remove`.
pub(super) type Cleared = BTreeMap<Vec<String>, BTreeSet<String>>;

/// What became of a document.
pub struct Finished {
    pub text: Option<String>,
    /// Where one layer undoes what another has written.
    pub hints: Vec<Fault>,
    pub(super) cleared: Cleared,
}

impl Overlay {
    /// Begin with the game's file, if any.
    pub fn new(path: &str, text: Option<String>) -> Self {
        Self {
            path: path.into(),
            own: text.as_ref().map_or(0, String::len),
            text,
            data: None,
            by: Written::default(),
            warnings: Vec::new(),
            cleared: Cleared::new(),
        }
    }

    /// Add a replacement or a patch of the named layer. All files of a set share the bytes that are `left`. What the
    /// game itself has costs nothing.
    pub fn put_bounded(&mut self, name: &str, path: &str, text: &str, left: &mut usize) -> Result<()> {
        let source = format!("mods/{name}/{path}");
        if target(path) != self.path {
            return Err(Fault::new(format!("this file cannot change `{}`", self.path))
                .at(source, 0)
                .fix("use the same path with .add before its extension"));
        }
        budget::take(left, &source, text.len())?;
        let is_whole = self.path == path;
        if !path.ends_with(".toml") && !path.ends_with(".json") {
            self.text = Some(text.into());
            return Ok(());
        }
        budget::syntax(*left, &source, text)?;
        let patch = text::parse(&source, text)?;
        budget::take(left, &source, budget::bytes(&patch))?;
        let kind = Kind::of(&self.path);
        let mut merge =
            Merge { name, source: &source, kind, cleared: &mut self.cleared, hints: &mut self.warnings, left };
        if is_whole {
            merge.cleared.clear();
            merge.replace(&patch, &mut self.by, &mut Vec::new());
            self.text = Some(text.into());
            self.data = None;
            return Ok(());
        }
        if self.data.is_none() {
            let base = self.text.as_deref().ok_or_else(|| {
                Fault::new(format!("there is no `{}` to change", self.path))
                    .at(&source, 0)
                    .fix("add the whole file first, or remove .add from the name")
            })?;
            self.data = Some(text::own(&self.path, base)?);
        }
        let Some(data) = &mut self.data else { return Ok(()) };
        merge.table(data, &patch, &mut self.by, &mut Vec::new()).map_err(|fault| fault.at(&source, 0))
    }

    /// The resolved text, and what the author of a layer should know.
    pub fn finish(self, left: &mut usize) -> Result<Finished> {
        let text = match &self.data {
            None => self.text,
            Some(data) => {
                let text = text::write(&self.path, data, self.own + TEXT).ok_or_else(|| {
                    Fault::new("the layers add more than 16 MiB to this file")
                        .at(&self.path, 0)
                        .fix("use smaller tables")
                })?;
                budget::take(left, &self.path, text.len().saturating_sub(self.own))?;
                Some(text)
            }
        };
        Ok(Finished { text, hints: self.warnings, cleared: self.cleared })
    }
}

/// Who has written a field last, or removed it. A long common prefix is stored only once, even for a patch with many
/// fields side by side.
#[derive(Default)]
struct Written {
    owner: Option<String>,
    removed: Option<String>,
    fields: BTreeMap<String, Written>,
}

impl Written {
    /// Anybody but this layer who has written something here.
    fn other(&self, name: &str) -> Option<&str> {
        let own = self.owner.as_deref().filter(|owner| *owner != name);
        own.or_else(|| self.fields.values().find_map(|field| field.other(name)))
    }
}

/// One file of a layer on its way into the document.
struct Merge<'a> {
    name: &'a str,
    source: &'a str,
    kind: Option<Kind>,
    cleared: &'a mut Cleared,
    hints: &'a mut Vec<Fault>,
    left: &'a mut usize,
}

fn invalid(why: impl Into<String>) -> Fault {
    Fault::new(why).fix("use a table of fields and a list of names to remove")
}

/// What a table of a mod can do instead of changing a part of a shared value.
fn part_of(constant: &str, keys: &[&str]) -> Fault {
    let instead = match keys {
        [.., "entities" | "parts"] => String::new(),
        ["entities", name] => {
            format!("add `remove = [\"{name}\"]` at the top of the file and write all of it here, or ")
        }
        [.., "parts", name] => {
            format!("add `remove = [\"parts.{name}\"]` to the entity around it and write all of it here, or ")
        }
        [.., name] => format!("add `remove = [\"{name}\"]` beside it and write all of it here, or "),
        [] => String::new(),
    };
    Fault::new(format!("`{}` is the value `${constant}`, and a mod cannot change a part of it", keys.join("/")))
        .fix(format!("{instead}change `{constant}` where it is defined"))
}

impl Merge<'_> {
    /// The name of the shared value that stands here.
    fn constant<'v>(&self, value: &'v Value) -> Option<&'v str> {
        let name = value.as_str()?.strip_prefix('$').filter(|name| !name.starts_with('$'))?;
        self.kind.is_some_and(|kind| kind != Kind::Values).then_some(name)
    }

    fn hint(&mut self, cause: String) {
        if self.hints.len() < HINTS {
            let fault = Fault::new(format!("{WARNING}{cause}")).at(self.source, 0);
            self.hints.push(fault.fix("change the mod order to choose the other one"));
        }
    }

    /// This layer decides the field from here on.
    fn claim(&mut self, by: &mut Written, keys: &[&str]) {
        by.fields.clear();
        if let Some(other) = by.owner.replace(self.name.to_owned()).filter(|other| other != self.name) {
            let name = self.name;
            self.hint(format!("both `{other}` and `{name}` write `{}`, `{name}` wins", keys.join("/")));
        }
    }

    /// A whole file forgets who has written what it does not have.
    fn replace<'k>(&mut self, value: &'k Value, by: &mut Written, keys: &mut Vec<&'k str>) {
        by.removed = None;
        let Some(table) = value.as_object().filter(|table| !table.is_empty()) else { return self.claim(by, keys) };
        by.owner = None;
        by.fields.retain(|key, _| table.contains_key(key));
        for (key, value) in table {
            keys.push(key);
            self.replace(value, by.fields.entry(key.clone()).or_default(), keys);
            keys.pop();
        }
    }

    fn table<'k>(&mut self, to: &mut Value, patch: &'k Value, by: &mut Written, keys: &mut Vec<&'k str>) -> Result<()> {
        if let Some(other) = by.removed.take().filter(|other| other != self.name) {
            let name = self.name;
            self.hint(format!("`{other}` removes `{}` and `{name}` writes it, `{name}` wins", keys.join("/")));
        }
        let Some(table) = patch.as_object() else {
            if keys.is_empty() {
                return Err(invalid("an addition must be a table"));
            }
            self.claim(by, keys);
            *to = patch.clone();
            return Ok(());
        };
        if !to.is_object() {
            if let Some(constant) = self.constant(to) {
                return Err(part_of(constant, keys));
            }
            *to = Value::Object(Default::default());
        }
        if table.is_empty() && by.fields.is_empty() && !keys.is_empty() {
            self.claim(by, keys);
        }
        self.remove(to, patch, by, keys)?;
        for (key, value) in table.iter().filter(|(key, _)| key.as_str() != "remove") {
            by.owner = None;
            keys.push(key);
            self.table(&mut to[key.as_str()], value, by.fields.entry(key.clone()).or_default(), keys)?;
            keys.pop();
        }
        Ok(())
    }

    fn remove(&mut self, to: &mut Value, patch: &Value, by: &mut Written, keys: &[&str]) -> Result<()> {
        let is_scene = self.kind == Some(Kind::Scene) && keys.is_empty();
        // Here the builder knows `remove` too, and takes away what included scenes and prefabs bring.
        let native = is_scene
            || self.kind == Some(Kind::Prefab) && keys.is_empty()
            || self.kind.is_some() && keys.len() >= 2 && matches!(keys[keys.len() - 2], "entities" | "parts");
        let own: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
        if let Some(names) = patch.get("remove") {
            let old = to.get("remove").map(list).unwrap_or_default();
            let mut listed: BTreeSet<&str> = old.iter().filter_map(Value::as_str).collect();
            let (mut all, mut cut) = (old.to_vec(), Cut::default());
            for name in list(names) {
                let name = name
                    .as_str()
                    .filter(|name| !name.is_empty() && name.split('.').count() <= 48)
                    .ok_or_else(|| invalid("invalid name in remove"))?;
                let steps = steps(name, is_scene, native);
                budget::take(self.left, self.source, steps.len() * budget::NODE)?;
                // The builder takes the parts away before the value brings them again.
                let mut node = (native && steps.len() > 1 && steps[0] == "parts").then_some(&*to);
                for (i, step) in steps.iter().enumerate() {
                    let Some(value) = node else { break };
                    if let Some(constant) = self.constant(value) {
                        return Err(part_of(constant, &[keys, &steps[..i]].concat()));
                    }
                    node = value.get(step);
                }
                let gone = cut.mark(to, &steps);
                if !native && !gone {
                    return Err(invalid(format!("no field `{name}` to remove")));
                }
                if gone && native {
                    self.clear(&own, name)?;
                }
                if let Some(other) = forget(by, &steps, self.name) {
                    let own = self.name;
                    self.hint(format!(
                        "`{other}` writes `{}` and `{own}` removes it",
                        [keys, &steps[..]].concat().join("/")
                    ));
                }
                if native && listed.insert(name) {
                    all.push(name.into());
                }
            }
            cut.apply(to);
            if native {
                to["remove"] = Value::Array(all);
            }
        }
        if !native {
            return Ok(());
        }
        // The builder removes entities and single fields after everything else, so one that this layer writes again
        // leaves the list. Components and parts are removed before the changes, so they stay in it.
        let Some(removals) = to.get_mut("remove") else { return Ok(()) };
        let again = |name: &str| {
            (is_scene || name.contains('.') && !name.starts_with("parts."))
                && steps(name, is_scene, native).iter().try_fold(patch, |node, key| node.get(key)).is_some()
        };
        if is_scene {
            // Those of included scenes still have to go before the new ones come.
            for name in list(removals).iter().filter_map(Value::as_str).filter(|name| again(name)) {
                self.cleared.entry(Vec::new()).or_default().insert(name.to_owned());
            }
        } else if let Some(old) = self.cleared.get_mut(&own) {
            old.retain(|name| !again(name));
        }
        let left: Vec<Value> =
            list(removals).iter().filter(|name| !name.as_str().is_some_and(again)).cloned().collect();
        if left.len() < list(removals).len() {
            *removals = Value::Array(left);
        }
        Ok(())
    }

    fn clear(&mut self, keys: &[String], name: &str) -> Result<()> {
        let names = match self.cleared.get_mut(keys) {
            Some(names) => names,
            None => {
                budget::stored_path(self.left, self.source, keys, name)?;
                self.cleared.entry(keys.to_vec()).or_default()
            }
        };
        names.insert(name.to_owned());
        Ok(())
    }
}

/// One name alone is meant as a list of it.
fn list(names: &Value) -> &[Value] {
    names.as_array().map_or_else(|| std::slice::from_ref(names), Vec::as_slice)
}

/// The keys of a name in `remove`. Both `parts.gun.sight` and `parts.gun.parts.sight` are the same part.
fn steps(name: &str, is_scene: bool, native: bool) -> Vec<&str> {
    let parts = if is_scene { Some(name) } else { name.strip_prefix("parts.").filter(|_| native) };
    let Some(parts) = parts else { return name.split('.').collect() };
    let mut steps = Vec::new();
    let mut names = parts.split('.').peekable();
    while let Some(part) = names.next() {
        // The word itself, between two names.
        if part == "parts" && !steps.is_empty() && names.peek().is_some() {
            continue;
        }
        steps.push(if is_scene && steps.is_empty() { "entities" } else { "parts" });
        steps.push(part);
    }
    steps
}

/// Nobody has written what is gone. Gives one who had.
fn forget(by: &mut Written, steps: &[&str], name: &str) -> Option<String> {
    let mut node = by;
    for step in steps {
        node = node.fields.entry((*step).to_owned()).or_default();
    }
    let old = std::mem::replace(node, Written { removed: Some(name.to_owned()), ..Written::default() });
    old.other(name).map(str::to_owned)
}

/// Everything that one `remove` takes away. Each table is gone through only once, however long the list is.
#[derive(Default)]
struct Cut<'a> {
    gone: bool,
    below: BTreeMap<&'a str, Cut<'a>>,
}

impl<'a> Cut<'a> {
    /// Whether there was something to remove.
    fn mark(&mut self, from: &Value, steps: &[&'a str]) -> bool {
        let (mut cut, mut node) = (self, from);
        for step in steps {
            budget::step(1);
            let Some(next) = node.get(step) else { return false };
            node = next;
            cut = cut.below.entry(step).or_default();
            if cut.gone {
                return false;
            }
        }
        cut.gone = true;
        true
    }

    fn apply(&self, to: &mut Value) {
        let Some(table) = to.as_object_mut() else { return };
        if self.below.values().any(|cut| cut.gone) {
            table.retain(|key, _| {
                budget::step(1);
                !self.below.get(key.as_str()).is_some_and(|cut| cut.gone)
            });
        }
        for (key, cut) in self.below.iter().filter(|(_, cut)| !cut.gone) {
            if let Some(inner) = table.get_mut(*key) {
                cut.apply(inner);
            }
        }
    }
}
