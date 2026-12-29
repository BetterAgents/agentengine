//! File overlays. A replacement starts a new document. An addition changes only the named
//! fields. Keep the original texts as well as the resolved one, for source locations.
mod aliases;
mod budget;
mod source;
pub(crate) use aliases::Aliases;
pub(crate) use budget::{Copies, bytes, cost as copy_cost, declaration, dependency, embedding, part_name, references};

use crate::file::{Data, File, Kind, Node, VALUES};
use crate::{Edits, Scenes, WARNING};
use agentengine_core::{Fault, Result};
use agentengine_reflect::{StateHash, Value, serde_json};
use agentengine_world::{Entity, Types, World};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The file a patch changes. A normal file returns its own path.
pub fn target(path: &str) -> String {
    if let Some((base, ext @ ("toml" | "json"))) = path.rsplit_once('.')
        && let Some(base) = base.strip_suffix(".add")
    {
        return format!("{base}.{ext}");
    }
    path.into()
}

/// A TOML or JSON document built in layer order. Also used for the game's tuning tables.
pub struct Overlay {
    path: String,
    text: Option<String>,
    by: Written,
    warnings: Vec<Fault>,
    /// Names already removed from the literal document. The native removal must
    /// still run in case an included scene or a prefab supplies the same name.
    cleared: Cleared,
    /// Structured references receiving a partial edit, resolved after all constant edits.
    references: References,
}

type Cleared = BTreeMap<Vec<String>, BTreeSet<String>>;
type References = BTreeMap<Vec<String>, Reference>;

struct Reference {
    name: String,
    /// Removals written above this constant must run before its local edits.
    removed: Vec<Removal>,
}

struct Removal {
    /// Prefix of the reference path where the original `remove` was written.
    depth: usize,
    name: String,
    /// The part of the path still inside the constant.
    rest: String,
}

/// Store a long common prefix only once, even for a patch with many sibling fields.
/// Each key is literal, so a dot in a quoted key stays a dot.
#[derive(Default)]
struct Written {
    owner: Option<String>,
    fields: BTreeMap<String, Written>,
}

impl Written {
    fn mark<'a>(
        &mut self,
        name: &str,
        keys: &mut Vec<&'a str>,
        value: &'a Value,
        replace: bool,
        source: &str,
        warnings: &mut Vec<Fault>,
    ) {
        // Adding an empty table over fields keeps their writers. A replacement
        // clears them. An empty component of its own still has a writer.
        let keep_fields = !replace && !self.fields.is_empty();
        if let Some(table) = value.as_object().filter(|t| keep_fields || !t.is_empty()) {
            self.owner = None;
            if replace {
                self.fields.retain(|key, _| table.contains_key(key));
            }
            for (key, item) in table {
                keys.push(key);
                self.fields.entry(key.clone()).or_default().mark(name, keys, item, replace, source, warnings);
                keys.pop();
            }
        } else {
            self.fields.clear();
            if let Some(previous) = self.owner.replace(name.to_owned())
                && previous != name
                && warnings.len() < 256
            {
                let cause =
                    format!("{WARNING}both `{previous}` and `{name}` write `{}`, `{name}` wins", keys.join("/"));
                warnings.push(Fault::new(cause).at(source, 0).fix("change the mod order to choose the other value"));
            }
        }
    }
}

impl Overlay {
    /// Begin with the game's file, if any.
    pub fn new(path: &str, text: Option<String>) -> Self {
        Self {
            path: path.into(),
            text,
            by: Written::default(),
            warnings: Vec::new(),
            cleared: Cleared::new(),
            references: BTreeMap::new(),
        }
    }

    /// Add a replacement or a patch. The path is relative to the root of the named layer.
    pub fn put(&mut self, name: &str, path: &str, text: &str) -> Result<()> {
        self.put_bounded(name, path, text, &mut (512 << 20))
    }

    /// Apply a replacement or patch using the same remaining decoded bytes as the other files.
    pub fn put_bounded(&mut self, name: &str, path: &str, text: &str, left: &mut usize) -> Result<()> {
        let source = format!("mods/{name}/{path}");
        if target(path) != self.path {
            return Err(Fault::new(format!("this file cannot change `{}`", self.path))
                .at(source, 0)
                .fix("use the same path with .add before its extension"));
        }
        budget::take(left, &source, text.len())?;
        if !path.ends_with(".toml") && !path.ends_with(".json") {
            self.text = Some(text.into());
            return Ok(());
        }
        budget::syntax(*left, &source, text)?;
        let patch = parse(&source, text)?;
        budget::tree(left, &source, &patch)?;
        if self.path == path {
            self.cleared.clear();
            self.references.clear();
            self.by.mark(name, &mut Vec::new(), &patch, true, &source, &mut self.warnings);
            self.text = Some(text.into());
            return Ok(());
        }
        let base = self.text.as_deref().ok_or_else(|| {
            Fault::new(format!("there is no `{}` to change", self.path))
                .at(&source, 0)
                .fix("add the whole file first, or remove .add from the name")
        })?;
        budget::take(left, &source, base.len())?;
        budget::syntax(*left, &source, base)?;
        let mut data = parse(&self.path, base)?;
        budget::tree(left, &source, &data)?;
        merge(
            &mut data,
            &patch,
            &self.path,
            &mut Vec::new(),
            &mut self.cleared,
            &mut self.references,
            Some(&self.by),
            left,
        )
        .map_err(|f| f.at(&source, 0))?;
        self.by.mark(name, &mut Vec::new(), &patch, false, &source, &mut self.warnings);
        self.store(&source, data, left)
    }

    fn store(&mut self, source: &str, data: Value, left: &mut usize) -> Result<()> {
        budget::spelling(*left, source, &data)?;
        let text = if self.path.ends_with(".json") {
            data.to_string()
        } else {
            toml::to_string(&data).map_err(|e| Fault::new(e.to_string()).at(source, 0).fix("correct the TOML"))?
        };
        if text.len() > 16 << 20 {
            return Err(Fault::new("the combined file exceeds 16 MiB").at(source, 0).fix("use smaller tables"));
        }
        budget::take(left, source, text.len())?;
        self.text = Some(text);
        Ok(())
    }

    /// A nested patch overrides only the corresponding fields of a table constant.
    /// In particular a later change to a different field of the constant still applies.
    fn fill_references(&mut self, shared: &Value, left: &mut usize) -> Result<BTreeSet<String>> {
        let mut used = BTreeSet::new();
        let mut current = parse(&self.path, self.text.as_deref().unwrap_or_default())?;
        let own = current.get_mut("values").map(Value::take).unwrap_or_default();
        for (keys, Reference { name, removed }) in &self.references {
            let Some(target) = keys.iter().try_fold(&mut current, |node, key| node.get_mut(key)) else { continue };
            let Some(base) = own.get(name).or_else(|| shared.get(name)) else {
                return Err(Fault::new(format!("there is no value `{name}`"))
                    .at(&self.path, 0)
                    .fix("define the constant or replace the entire component"));
            };
            if base.is_object() {
                budget::tree(left, &self.path, base)?;
                // Start with the definition just as for a literal table. This keeps
                // its declaration order and composes both sets of native removals.
                let mut resolved = base.clone();
                for cut in removed {
                    if remove(&mut resolved, &cut.rest) {
                        mark_cleared(&mut self.cleared, &keys[..cut.depth], &self.path, &cut.name, left)?;
                    }
                }
                merge(
                    &mut resolved,
                    target,
                    &self.path,
                    &mut keys.clone(),
                    &mut self.cleared,
                    &mut BTreeMap::new(),
                    None,
                    left,
                )
                .map_err(|fault| fault.at(&self.path, 0))?;
                *target = resolved;
                used.insert(name.clone());
            } else if !removed.is_empty() {
                return Err(Fault::new(format!("cannot remove a member of `{name}`, which is not a table"))
                    .at(&self.path, 0)
                    .fix("use a table constant or remove the whole value"));
            }
        }
        if !own.is_null() {
            current["values"] = own;
        }
        self.store(&self.path.clone(), current, left)?;
        Ok(used)
    }

    /// The resolved text and the places where two layers wrote the same field.
    pub fn finish(self) -> (Option<String>, Vec<Fault>) {
        (self.text, self.warnings)
    }
}

fn parse(path: &str, text: &str) -> Result<Value> {
    let wrong = |why: &str| Fault::new(why).at(path, 0).fix("correct the file before applying this layer");
    if text.len() > 16 << 20 {
        return Err(wrong("a layered text exceeds 16 MiB"));
    }
    let v: Value = if path.ends_with(".json") {
        serde_json::from_str(text).map_err(|e| wrong(&e.to_string()).at(path, e.line() as u32))?
    } else {
        toml::from_str(text).map_err(|e: toml::de::Error| {
            let at = e.span().map_or(0, |s| s.start.min(text.len()));
            let line = text.as_bytes()[..at].iter().filter(|&&b| b == b'\n').count() as u32 + 1;
            wrong(e.message()).at(path, line)
        })?
    };
    fn bounded(value: &Value, depth: usize, left: &mut usize) -> bool {
        if depth > 48 || *left == 0 {
            return false;
        }
        *left -= 1;
        match value {
            Value::Array(items) => items.iter().all(|v| bounded(v, depth + 1, left)),
            Value::Object(table) => table.iter().all(|(k, v)| k.len() <= 1024 && bounded(v, depth + 1, left)),
            _ => true,
        }
    }
    if !bounded(&v, 0, &mut 1_000_000) {
        return Err(wrong("too many or too deeply nested fields in this layer"));
    }
    Ok(v)
}

fn mark_cleared(cleared: &mut Cleared, keys: &[String], file: &str, name: &str, left: &mut usize) -> Result<()> {
    if let Some(old) = cleared.get_mut(keys) {
        old.insert(name.to_owned());
    } else {
        budget::stored_path(left, file, keys, name)?;
        cleared.insert(keys.to_vec(), [name.to_owned()].into());
    }
    Ok(())
}

fn remove(target: &mut Value, path: &str) -> bool {
    let Some(table) = target.as_object_mut() else { return false };
    if let Some((first, rest)) = path.split_once('.') {
        return table.get_mut(first).is_some_and(|v| remove(v, rest));
    }
    table.shift_remove(path).is_some()
}

/// Paths with a common prefix are consecutive. Do not scan every unrelated
/// constant on each scalar assignment or removal.
fn discard(references: &mut References, prefix: &[String]) {
    use std::ops::Bound::{Included, Unbounded};
    while let Some((path, _)) = references.range::<[String], _>((Included(prefix), Unbounded)).next() {
        if !path.starts_with(prefix) {
            break;
        }
        references.remove(&path.clone());
    }
}

/// A partial edit of a constant is a table of changes until all writers
/// of the constant itself are known. A removal is a partial edit too.
fn open_reference(
    to: &mut Value,
    file: &str,
    keys: &[String],
    references: &mut References,
    left: &mut usize,
) -> Result<()> {
    if matches!(Kind::of(file), Some(Kind::Scene | Kind::Prefab))
        && let Some(name) = to.as_str().and_then(|text| text.strip_prefix('$')).filter(|s| !s.starts_with('$'))
    {
        budget::stored_path(left, file, keys, name)?;
        references.insert(keys.to_vec(), Reference { name: name.to_owned(), removed: Vec::new() });
        *to = Value::Object(Default::default());
    }
    Ok(())
}

fn remove_local(
    to: &mut Value,
    file: &str,
    keys: &[String],
    name: &str,
    native: bool,
    references: &mut References,
    left: &mut usize,
) -> Result<bool> {
    use std::borrow::Cow;
    // Both parts.gun.sight and parts.gun.parts.sight name the same part.
    let path = if keys.is_empty() && Kind::of(file) == Some(Kind::Scene) {
        Cow::Owned(format!("entities.{name}"))
    } else if native && let Some(parts) = name.strip_prefix("parts.") {
        Cow::Owned(format!("parts.{}", parts.replace(".parts.", ".").replace('.', ".parts.")))
    } else {
        Cow::Borrowed(name)
    };
    let mut prefix = keys.to_vec();
    let mut target = to;
    let mut path = path.as_ref();
    while let Some((key, rest)) = path.split_once('.') {
        let Some(child) = target.get_mut(key) else { return Ok(false) };
        prefix.push(key.to_owned());
        if native {
            open_reference(child, file, &prefix, references, left)?;
        }
        if native && let Some(reference) = references.get_mut(&prefix) {
            budget::stored_path(left, file, &[], name)?;
            budget::take(left, file, rest.len())?;
            reference.removed.push(Removal { depth: keys.len(), name: name.into(), rest: rest.into() });
        }
        target = child;
        path = rest;
    }
    let gone = remove(target, path);
    if gone && !references.is_empty() {
        prefix.push(path.to_owned());
        discard(references, &prefix);
    }
    Ok(gone)
}

/// A scene starts with entities, a prefab with parts. Below either,
/// each step into another collection goes through a name and then `parts`.
fn declarations(kind: Kind, keys: &[String]) -> bool {
    let Some((first, rest)) = keys.split_first() else { return false };
    matches!((kind, first.as_str()), (Kind::Scene, "entities") | (Kind::Prefab, "parts"))
        && rest.chunks(2).all(|pair| matches!(pair, [_, parts] if parts == "parts"))
}

fn merge(
    to: &mut Value,
    patch: &Value,
    file: &str,
    keys: &mut Vec<String>,
    cleared: &mut Cleared,
    references: &mut References,
    previous: Option<&Written>,
    left: &mut usize,
) -> Result<()> {
    let invalid = |why: String| Fault::new(why).fix("use a table of fields and a list of names to remove");
    let Some(table) = patch.as_object() else {
        if keys.is_empty() {
            return Err(invalid("an addition must be a table".into()));
        }
        if !references.is_empty() {
            discard(references, keys);
        }
        *to = patch.clone();
        return Ok(());
    };
    if !to.is_object() {
        open_reference(to, file, keys, references, left)?;
        *to = Value::Object(Default::default());
    }
    let scene = Kind::of(file) == Some(Kind::Scene);
    let native = (scene && keys.is_empty())
        || (Kind::of(file) == Some(Kind::Prefab) && keys.is_empty())
        || keys.len() >= 2 && matches!(keys[keys.len() - 2].as_str(), "entities" | "parts") && Kind::of(file).is_some();
    if let Some(names) = table.get("remove") {
        let names = names.as_array().map_or_else(|| std::slice::from_ref(names), Vec::as_slice);
        let mut retained = BTreeSet::new();
        if let Some(old) = to.get("remove") {
            let values = old.as_array().map_or_else(|| std::slice::from_ref(old), Vec::as_slice);
            retained.extend(values.iter().filter_map(Value::as_str).map(str::to_owned));
        }
        for name in names {
            let name = name
                .as_str()
                .filter(|s| !s.is_empty() && s.split('.').count() <= 48)
                .ok_or_else(|| invalid("invalid name in remove".into()))?;
            let gone = remove_local(to, file, keys, name, native, references, left)?;
            if !native && !gone {
                return Err(invalid(format!("no field `{name}` to remove")));
            }
            if native {
                if gone {
                    mark_cleared(cleared, keys, file, name, left)?;
                }
                let list = &mut to["remove"];
                if !list.is_array() {
                    let old = list.take();
                    *list = Value::Array((!old.is_null()).then_some(old).into_iter().collect());
                }
                if let Value::Array(list) = list
                    && retained.insert(name.to_owned())
                {
                    list.push(Value::String(name.into()));
                }
            }
        }
    }
    // Scene entities and dotted component fields are removed after declarations.
    // Whole components and named parts are reset before local changes, so keep
    // those resets when a later layer changes only one of their fields.
    if native && let Some(removals) = to.get_mut("remove") {
        let added = if scene && keys.is_empty() { patch.get("entities") } else { Some(patch) };
        let restored = |name: &str| {
            if !(scene && keys.is_empty()) && (!name.contains('.') || name.starts_with("parts.")) {
                return None;
            }
            name.split('.').try_fold(added?, |node, key| node.get(key))
        };
        let entity = scene && keys.is_empty();
        if entity {
            // This removal no longer belongs at the end of the scene. Keep
            // its meaning for declarations inherited from included scenes.
            let names = removals.as_array().map_or_else(|| std::slice::from_ref(&*removals), Vec::as_slice);
            for name in names.iter().filter_map(Value::as_str).filter(|name| restored(name).is_some()) {
                cleared.entry(Vec::new()).or_default().insert(name.to_owned());
            }
        }
        let keep = |value: &Value| value.as_str().is_none_or(|name| restored(name).is_none());
        if let Some(list) = removals.as_array_mut() {
            list.retain(keep);
        } else if !keep(removals) {
            *removals = Value::Array(Vec::new());
        }
        if !entity && let Some(old) = cleared.get_mut(keys) {
            old.retain(|name| restored(name).is_none());
        }
    }
    // Different spellings of a numeric field may be aliases. Even before
    // types are known, preserve their last-write order in the text and hash.
    // Never reorder entity or part declarations, including table constants.
    let number = |value: &Value| value.is_number() || value.as_str().is_some_and(|s| s.starts_with('$'));
    if let Some(kind @ (Kind::Scene | Kind::Prefab | Kind::Values)) = Kind::of(file)
        && !declarations(kind, keys)
        && let Some(current) = to.as_object_mut()
        // When expanding a constant, replay the local fields in the order
        // already established by their writers, even over existing keys.
        && previous.is_none_or(|old| old.fields.keys().any(|key| !table.contains_key(key) && current.get(key).is_some_and(number)))
    {
        current.retain(|key, _| key == "remove" || !table.get(key).is_some_and(number));
    }
    let unwritten = Written::default();
    for (key, value) in table.iter().filter(|(key, _)| key.as_str() != "remove") {
        keys.push(key.clone());
        let old = previous.map(|writer| writer.fields.get(key).unwrap_or(&unwritten));
        merge(&mut to[key], value, file, keys, cleared, references, old, left)?;
        keys.pop();
    }
    Ok(())
}

/// A comment or formatting change must not turn inherited fields into
/// literals. Compare raw fields, including declaration order and signed zero.
/// The temporary trees are dropped before the layer is rebuilt.
fn same_fields(path: &str, a: &str, b: &str, mut left: usize) -> Result<bool> {
    let mut read = |text: &str| {
        budget::syntax(left, path, text)?;
        let value = parse(path, text)?;
        budget::tree(&mut left, path, &value)?;
        Ok::<_, Fault>(value)
    };
    Ok(crate::reload::same_save(&read(a)?, &read(b)?))
}

/// A direct edit of a layered document replaces its effective text, while
/// resets which are still present retain their meaning under new byte offsets.
struct Edited {
    text: String,
    removed: Arc<Cleared>,
}

impl Edited {
    fn overlay(&self, path: &str, left: &mut usize) -> Result<Overlay> {
        budget::take(left, path, self.text.len())?;
        budget::syntax(*left, path, &self.text)?;
        let data = parse(path, &self.text)?;
        budget::tree(left, path, &data)?;
        let mut doc = Overlay::new(path, Some(self.text.clone()));
        for (keys, names) in self.removed.iter() {
            // The direct input itself retains the earlier reset names, even
            // when this edit no longer needs all of them.
            for (index, name) in names.iter().enumerate() {
                budget::stored_path(left, path, if index == 0 { keys } else { &[] }, name)?;
            }
            let Some(node) = keys.iter().try_fold(&data, |node, key| node.get(key)) else { continue };
            let mut keep = BTreeSet::new();
            let mut retain = |name: &str| -> Result<()> {
                if names.contains(name) && !keep.contains(name) {
                    budget::stored_path(left, path, if keep.is_empty() { keys } else { &[] }, name)?;
                    keep.insert(name.to_owned());
                }
                Ok(())
            };
            if let Some(removed) = node.get("remove") {
                let list = removed.as_array().map_or_else(|| std::slice::from_ref(removed), Vec::as_slice);
                for name in list.iter().filter_map(Value::as_str) {
                    retain(name)?;
                }
            }
            // An include can be introduced by a later layer.
            if keys.is_empty()
                && let Some(entities) = node.get("entities").and_then(Value::as_object)
            {
                for name in entities.keys() {
                    retain(name)?;
                }
            }
            if !keep.is_empty() {
                doc.cleared.insert(keys.clone(), keep);
            }
        }
        Ok(doc)
    }
}

#[derive(Default)]
pub(crate) struct Sources {
    /// The pre-layer definitions share their parsed files with the resolved scenes.
    original: Option<Box<Scenes>>,
    /// Keep the original edits in order. The parsed files are shared with
    /// source lookup, so another layering call need not copy their text.
    layers: Vec<(String, String, Arc<File>)>,
    /// Only the latest direct edit of any layered file is needed.
    edited: BTreeMap<String, Arc<Edited>>,
    /// Preserve the most recent spelling of a resolved file
    /// only while it still says what the original layers produce.
    spelling: BTreeMap<String, Arc<str>>,
    /// Logical paths of resets, before conversion to source locations.
    removed: BTreeMap<String, Arc<Cleared>>,
    /// Allowance before resolving these layers, for direct reloads of the base.
    limit: usize,
    introduced: std::sync::OnceLock<Arc<Introductions>>,
    /// Remaining bytes after parsing and resolving the documents, before building templates.
    remaining: usize,
    cleared: BTreeMap<String, BTreeSet<u32>>,
    /// Remove these included entities before applying their new declarations.
    recreated: BTreeMap<String, BTreeSet<String>>,
    files: BTreeMap<String, Vec<Arc<File>>>,
    pub(super) constants: BTreeMap<String, BTreeSet<String>>,
    pub(super) warnings: Vec<Fault>,
}

pub(crate) struct Introductions {
    types: Types,
    files: BTreeMap<String, Introduced>,
}

impl Introductions {
    fn added(&self, origin: &crate::Origin) -> bool {
        self.files.get(&origin.file).is_some_and(|file| file.names.contains(&origin.name))
    }
}

struct Introduced {
    inputs: Vec<String>,
    names: BTreeSet<String>,
}

/// Binding the stamp to both handles prevents a new entity in the same slot or
/// a new adoption into another group from taking over a previous declaration.
fn stamp(entity: Entity, origin: &crate::Origin) -> u64 {
    let mut hash = StateHash::new();
    hash.word(entity.to_bits());
    hash.word(origin.group.to_bits());
    hash.bytes(origin.file.as_bytes());
    hash.bytes(origin.name.as_bytes());
    hash.finish()
}

/// An unstamped instance of a layer declaration may be a replacement or an old save.
/// Once that declaration leaves the layer, its name alone would look like ordinary
/// stock on the next reload. Remember the exception on the instance across saves.
pub(crate) fn protected(
    world: &mut World,
    old: Option<&Introductions>,
    new: Option<&Introductions>,
    changes: &mut Vec<crate::Change>,
) -> BTreeSet<Entity> {
    let mut protected: BTreeSet<_> = world.protected_sources().collect();
    let Some(old) = old else { return protected };
    let mut remember = Vec::new();
    for (entity, origin) in world.all::<crate::Origin>() {
        if !old.added(origin) || world.source_stamp(entity) == Some(stamp(entity, origin)) {
            continue;
        }
        if protected.insert(entity) && !new.is_some_and(|next| next.added(origin)) {
            remember.push(entity);
        }
    }
    for entity in remember {
        let name = world.label(entity);
        if let Some(stale) = world.source_stamp(entity) {
            changes.push(crate::Change {
                path: format!("{name}/source_stamp"),
                before: stale.into(),
                after: Value::Null,
            });
        }
        world.protect_source(entity);
        changes.push(crate::Change {
            path: format!("{name}/source_protected"),
            before: Value::Null,
            after: true.into(),
        });
    }
    protected
}

/// A surviving definition can move between stock and a layer without
/// changing a single field. A stamp is saved and hashed, so report it too.
pub(crate) fn transfer(
    world: &mut World,
    entity: Entity,
    old: Option<&Introductions>,
    new: Option<&Introductions>,
) -> Option<crate::Change> {
    let origin = world.get::<crate::Origin>(entity)?;
    let was = old.is_some_and(|added| added.added(origin));
    let now = new.is_some_and(|added| added.added(origin));
    if was == now {
        return None;
    }
    let before = world.source_stamp(entity);
    let after = now.then(|| stamp(entity, origin));
    world.set_source_stamp(entity, after);
    Some(crate::Change {
        path: format!("{}/source_stamp", world.label(entity)),
        before: before.into(),
        after: after.into(),
    })
}

impl Scenes {
    fn stock(&self) -> &Self {
        self.sources.as_ref().and_then(|sources| sources.original.as_deref()).unwrap_or(self)
    }

    pub(crate) fn copies_fit(&self, path: &str, total: usize) -> bool {
        self.sources.as_ref().is_none_or(|sources| {
            self.cache().copies.get_or_insert_with(|| Box::new(Copies::new(sources.remaining))).reserve(path, total)
        })
    }

    /// A native removal is satisfied if a layer has already removed the local definition.
    pub(crate) fn cleared(&self, file: &File, at: u32) -> bool {
        self.sources
            .as_ref()
            .and_then(|sources| sources.cleared.get(&file.path))
            .is_some_and(|places| places.contains(&at))
    }

    pub(crate) fn recreated(&self, path: &str) -> Option<&BTreeSet<String>> {
        self.sources.as_ref()?.recreated.get(path)
    }

    /// A recreated entity has the same merged text as a partial override.
    /// Record that difference only for files that actually contain such a reset.
    pub(crate) fn hash_file(&self, file: &File, hash: &mut StateHash) {
        file.root.hash(hash);
        if let Some(names) = self.recreated(&file.path) {
            hash.bytes(b"recreated entities");
            hash.word(names.len() as u64);
            for name in names {
                hash.bytes(name.as_bytes());
            }
        }
    }

    /// A missing file may take away only an actual instance of its old definition.
    /// An absent stamp in an older save leaves the entity alone.
    pub fn missing_instance(&self, world: &World, entity: Entity, origin: &crate::Origin) -> bool {
        world.source_stamp(entity) == Some(stamp(entity, origin))
            && !self
                .template_in(world.types(), &origin.file, &[])
                .is_some_and(|template| origin.name.is_empty() || template.find(&origin.name).is_some())
    }

    pub(crate) fn mark_instances(&self, world: &mut World, entities: impl IntoIterator<Item = Entity>) {
        let Some(added) = self.introduced(world.types()) else { return };
        for entity in entities {
            if let Some(origin) = world.get::<crate::Origin>(entity)
                && added.added(origin)
            {
                world.set_source_stamp(entity, Some(stamp(entity, origin)));
            }
        }
    }

    pub(crate) fn introduced(&self, types: &Types) -> Option<Arc<Introductions>> {
        let sources = self.sources.as_ref()?;
        let original = sources.original.as_ref()?;
        if let Some(known) = sources.introduced.get().filter(|known| crate::same_types(&known.types, types)) {
            return Some(known.clone());
        }
        // Inspection with missing component registrations must not change a later load.
        // Keep partial comparisons local and only share a complete, matching result.
        let (files, complete) = self.differences(types, original);
        let added = Arc::new(Introductions { types: types.clone(), files });
        if complete {
            let _ = sources.introduced.set(added.clone());
        }
        Some(added)
    }

    /// Definitions introduced by file layers, including included entities and prefab parts.
    /// A runtime change or adoption never enters either template. A scene marker or a
    /// prefab root has the empty name. The input files let a save identify its contributing layers.
    pub fn additions(&self, types: &Types, mut visit: impl FnMut(&str, &[String], &BTreeSet<String>)) {
        if let Some(added) = self.introduced(types) {
            for (file, changes) in &added.files {
                visit(file, &changes.inputs, &changes.names);
            }
        }
    }

    /// A maker can expand a different set of templates under other registrations.
    /// Inspecting those templates must neither spend nor bypass the live allowance.
    fn for_comparison(&self) -> Self {
        self.with_cache(Default::default())
    }

    fn differences(&self, types: &Types, original: &Scenes) -> (BTreeMap<String, Introduced>, bool) {
        let mut added = BTreeMap::new();
        let mut complete = true;
        // Build scratch templates only for this comparison. The original can have an error
        // which a replacement fixed. When uncertain, keep the saved entities.
        let original = original.for_comparison();
        let resolved = self.for_comparison();
        for (path, file) in &self.files {
            if !matches!(file.kind, Kind::Scene | Kind::Prefab) {
                continue;
            }
            let Some(current) = resolved.template_in(types, path, &[]).filter(|t| t.faults.is_empty()) else {
                complete = false;
                continue;
            };
            let was = original.template_in(types, path, &[]);
            if original.files.contains_key(path) && was.as_ref().is_none_or(|old| !old.faults.is_empty()) {
                complete = false;
                continue;
            }
            let mut names = BTreeSet::new();
            if was.is_none() {
                names.insert(String::new());
            }
            names.extend(
                current
                    .names()
                    .filter(|name| was.as_ref().is_none_or(|old| old.find(name).is_none()))
                    .map(str::to_owned),
            );
            if !names.is_empty() {
                let mut inputs = current.uses.iter().cloned().collect::<Vec<_>>();
                if inputs.iter().any(|path| {
                    self.files.get(path).is_some_and(|file| !file.used.is_empty())
                        || self.sources.as_ref().is_some_and(|sources| sources.constants.contains_key(path))
                }) {
                    inputs.push(VALUES.into());
                }
                added.insert(path.clone(), Introduced { inputs, names });
            }
        }
        (added, complete)
    }

    /// Apply (layer name, asset path, text) in precedence order. The file read for a
    /// replacement precedes its addition. A game with no layers need not call this.
    pub fn layered(&self, files: impl IntoIterator<Item = (String, String, String)>) -> Result<Self> {
        self.layered_bounded(files, &mut (512 << 20))
    }

    /// Resolve all scenes against the allowance left by the pack, other documents and tables.
    pub fn layered_bounded<S: AsRef<str>>(
        &self,
        files: impl IntoIterator<Item = (S, S, S)>,
        left: &mut usize,
    ) -> Result<Self> {
        // Appending layers is equivalent to applying them all in one call.
        // Merged TOML alone cannot preserve resets or partially patched constants.
        let original = self.stock();
        let previous = self.sources.iter().flat_map(|sources| &sources.layers);
        let edited = self.sources.as_ref().map(|s| s.edited.clone()).unwrap_or_default();
        let spelling = self.sources.as_ref().map(|s| s.spelling.clone()).unwrap_or_default();
        Self::apply_layers(original, edited, spelling, previous, files, *left, left)
    }

    fn apply_layers<'a, S: AsRef<str>>(
        original: &Self,
        edited: BTreeMap<String, Arc<Edited>>,
        spelling: BTreeMap<String, Arc<str>>,
        previous: impl IntoIterator<Item = &'a (String, String, Arc<File>)>,
        files: impl IntoIterator<Item = (S, S, S)>,
        limit: usize,
        left: &mut usize,
    ) -> Result<Self> {
        let mut documents = BTreeMap::new();
        let mut sources = Sources { limit, edited, ..Sources::default() };
        for (path, edit) in &sources.edited {
            documents.insert(path.clone(), edit.overlay(path, left)?);
            sources.files.insert(path.clone(), Vec::new());
        }
        let mut add = |name: &str, path: &str, text: &str, previous: Option<&Arc<File>>| -> Result<()> {
            let key = target(path);
            if Kind::of(&key).is_none() {
                return Ok(());
            }
            use std::collections::btree_map::Entry;
            let doc = match documents.entry(key.clone()) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let stock = original.text(&key).filter(|_| key != path);
                    if let Some(text) = stock {
                        budget::take(left, &key, text.len())?;
                    }
                    entry.insert(Overlay::new(&key, stock.map(str::to_owned)))
                }
            };
            doc.put_bounded(name, path, text, left)?;
            let list = sources
                .files
                .entry(key.clone())
                .or_insert_with(|| original.files.get(&key).cloned().into_iter().collect());
            if key == path {
                list.clear();
            }
            // Keep literal key locations here. Only the combined file resolves $ references.
            let file = previous
                .cloned()
                .unwrap_or_else(|| Arc::new(File::parse(&format!("mods/{name}/{path}"), Kind::Values, text, None)));
            list.push(file.clone());
            sources.layers.push((name.into(), path.into(), file));
            Ok(())
        };
        for (name, path, file) in previous {
            add(name, path, &file.text, Some(file))?;
        }
        for (name, path, text) in files {
            add(name.as_ref(), path.as_ref(), text.as_ref(), None)?;
        }
        if documents.is_empty() {
            return Ok(original.clone());
        }
        if documents.values().any(|doc| !doc.references.is_empty()) {
            let values = documents.get(VALUES).and_then(|doc| doc.text.as_deref()).or_else(|| original.text(VALUES));
            let shared = values.map(|text| parse(VALUES, text)).transpose()?.unwrap_or_default();
            for (path, doc) in &mut documents {
                if !doc.references.is_empty() {
                    sources.constants.insert(path.clone(), doc.fill_references(&shared, left)?);
                }
            }
        }
        for (path, text) in spelling {
            if let Some(doc) = documents.get_mut(&path)
                && let Some(resolved) = &doc.text
                && same_fields(&path, resolved, &text, *left)?
            {
                budget::stored_path(left, &path, &[], &path)?;
                budget::take(left, &path, text.len().saturating_mul(2))?;
                doc.text = Some(text.to_string());
                sources.spelling.insert(path, text);
            }
        }
        budget::expansions(original, &documents, left)?;
        let mut cleared = Vec::new();
        let texts = documents
            .into_iter()
            .map(|(key, mut doc)| {
                if !doc.cleared.is_empty() {
                    cleared.push((key.clone(), std::mem::take(&mut doc.cleared)));
                }
                let (text, warnings) = doc.finish();
                sources.warnings.extend(warnings);
                (key, text.map(Ok))
            })
            .collect::<Vec<_>>();
        let mut next = original.with(texts);
        for (path, removed) in cleared {
            let Some(file) = next.files.get(&path) else { continue };
            let removed = Arc::new(removed);
            sources.removed.insert(path.clone(), removed.clone());
            let places = sources.cleared.entry(path).or_default();
            for (keys, names) in removed.iter() {
                if keys.is_empty()
                    && file.kind == Kind::Scene
                    && file.root.get("include").is_some()
                    && let Some(entities) = file.root.get("entities")
                {
                    for name in names.iter().filter(|name| entities.get(name).is_some()) {
                        sources.recreated.entry(file.path.clone()).or_default().insert(name.clone());
                    }
                }
                let node = keys.iter().try_fold(&file.root, |node, key| node.get(key));
                let Some(removed) = node.and_then(|node| node.get("remove")) else { continue };
                let list = removed.list().unwrap_or_else(|| std::slice::from_ref(removed));
                places.extend(
                    list.iter().filter(|entry| entry.text().is_some_and(|s| names.contains(s))).map(|entry| entry.at),
                );
            }
        }
        sources.original = Some(Box::new(original.clone()));
        sources.remaining = *left;
        next.folder = None;
        next.sources = Some(Arc::new(sources));
        *next.cache() = Default::default();
        Ok(next)
    }

    /// A direct reload replaces the whole resolved file. A later addition
    /// must start from the edited file, with the other layers still in order.
    /// Reapplying them also resolves partial edits of changed shared constants.
    pub(crate) fn edited(&self, edits: &Edits) -> Result<Self, Vec<Fault>> {
        let Some(sources) = self.sources.as_ref().filter(|_| self.next_sources.is_none()) else {
            return Ok(self.with(edits.0.clone()));
        };
        let Some(original) = &sources.original else { return Ok(self.with(edits.0.clone())) };
        let mut changed = edits.0.clone();
        changed.retain(|path, text| match text {
            Some(Ok(text)) => self.text(path) != Some(text),
            Some(Err(_)) => true,
            None => self.files.contains_key(path),
        });
        if changed.is_empty() {
            return Ok(self.clone());
        }
        let mut spelling = sources.spelling.clone();
        let mut replaced = BTreeSet::new();
        let mut edited = sources.edited.clone();
        let mut left = sources.limit;
        let mut untouched = BTreeMap::new();
        let mut stock = BTreeMap::new();
        for (path, text) in changed {
            if sources.files.contains_key(&path)
                && let Some(Ok(next)) = &text
                && let Some(current) = self.text(&path)
                && same_fields(&path, current, next, sources.limit).map_err(|fault| vec![fault])?
            {
                spelling.insert(path, Arc::from(next.as_str()));
                continue;
            }
            spelling.remove(&path);
            replaced.insert(path.clone());
            // Check every new text before parsing it with the other files.
            // Even a previously untouched values.toml can expand in all scenes.
            if Kind::of(&path).is_some()
                && let Some(Ok(text)) = text
            {
                let removed = sources.removed.get(&path).cloned().unwrap_or_default();
                let edit = Edited { text, removed };
                if sources.files.contains_key(&path) {
                    edited.insert(path, Arc::new(edit));
                } else {
                    // An unrelated layer must not claim new stock entities.
                    // Resolve these edits on both sides of the comparison.
                    let doc = edit.overlay(&path, &mut left).map_err(|fault| vec![fault])?;
                    untouched.insert(path, doc);
                }
            } else {
                edited.remove(&path);
                stock.insert(path, text);
            }
        }
        if !untouched.is_empty() {
            budget::expansions(original, &untouched, &mut left).map_err(|fault| vec![fault])?;
            stock.extend(untouched.into_iter().map(|(path, doc)| (path, doc.text.map(Ok))));
        }
        let previous = sources.layers.iter().filter(|(_, path, _)| !replaced.contains(&target(path)));
        let mut base = original.with(stock);
        base.folder.clone_from(&self.folder);
        Self::apply_layers::<&str>(&base, edited, spelling, previous, [], sources.limit, &mut left)
            .map_err(|fault| vec![fault])
    }

    /// Compare resolved texts, including deletions. Use the returned copy with `reload`
    /// or `reload_map` so a failed edit also keeps the old source locations.
    pub fn towards(&self, next: &Self) -> (Self, Edits) {
        let mut edits = Edits::new();
        for key in self.files.keys().filter(|key| !next.files.contains_key(*key)) {
            edits = edits.delete(key);
        }
        for (path, file) in &next.files {
            // The same merged text can now be supplied entirely by a layer.
            // In that case the caller must still reload the live instances.
            if self.text(path) != Some(&file.text)
                || self.recreated(path) != next.recreated(path)
                || self.stock().text(path) != next.stock().text(path)
            {
                edits = edits.write(path, &file.text);
            }
        }
        if edits.is_empty() && (self.sources.is_some() || next.sources.is_some()) {
            let mut old = self.with_cache(Default::default());
            old.sources.clone_from(&next.sources);
            return (old, edits);
        }
        let mut old = self.clone();
        if !edits.is_empty() {
            old.next_sources = Some(next.sources.clone());
        }
        (old, edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentengine_reflect::{Component, Reflect};
    use agentengine_world::{Types, World};

    #[derive(Clone, Reflect, Component)]
    struct Ink {
        amount: u32,
        #[reflect(default)]
        strength: u32,
    }

    fn stock() -> Scenes {
        Scenes::from_texts([
            ("values.toml", "power = 1"),
            ("prefabs/tip.toml", "ink = { amount = 4, strength = \"$power\" }"),
            ("scenes/main.toml", "[entities.pen]\nprefab = 'tip'\n[entities.spare]\nink.amount = 6"),
        ])
    }

    fn world() -> World {
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Ink>();
        World::with_types(types)
    }

    fn layer(name: &str, path: &str, text: &str) -> (String, String, String) {
        (name.into(), path.into(), text.into())
    }

    #[test]
    fn additions_compose_and_report_the_real_sources() -> Result<()> {
        let scenes = stock().layered([
            layer("blue", "values.add.toml", "power = 21"),
            layer("blue", "prefabs/tip.add.toml", "ink.amount = 8"),
            layer("blue", "scenes/main.add.toml", "remove = ['spare']\n[entities.second]\nprefab = 'tip'"),
            layer("red", "scenes/main.add.toml", "[entities.pen]\nink.amount = 13"),
            layer("gold", "scenes/main.add.toml", "# last\n[entities.pen]\nink.amount = 16"),
        ])?;
        let mut world = world();
        let faults = scenes.check(world.types());
        assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        assert!(
            faults.iter().any(|f| f.cause.contains("red") && f.cause.contains("gold") && f.cause.contains("amount"))
        );
        scenes.load(&mut world, "main")?;
        assert!(world.find("spare").is_none());
        assert_eq!(scenes.scenes().collect::<Vec<_>>(), ["main"]);
        let pen = scenes.where_from(&world, "pen/ink/amount")?;
        assert_eq!(pen.value, 16);
        assert_eq!(pen.lines[0], ("mods/gold/scenes/main.add.toml".into(), 3, "ink.amount = 16".into()));
        let second = scenes.where_from(&world, "second/ink/amount")?;
        assert_eq!(second.value, 8);
        assert_eq!(second.lines[0].0, "mods/blue/prefabs/tip.add.toml");
        let power = scenes.where_from(&world, "second/ink/strength")?;
        assert_eq!(power.value, 21);
        assert_eq!(power.lines[0].0, "mods/blue/values.add.toml");
        Ok(())
    }

    #[test]
    fn local_constants_point_to_the_supplying_patch_even_when_shared_values_have_the_same_name() -> Result<()> {
        let stock = Scenes::from_texts([
            ("values.toml", "power = 6"),
            ("scenes/main.toml", "values.power = 4\nentities.pen.ink.amount = '$power'"),
        ]);
        let scenes = stock.layered([
            layer("one", "scenes/main.add.toml", "values.power = 8"),
            layer("two", "scenes/main.add.toml", "# local\nvalues.power = 10"),
            layer("three", "values.add.toml", "power = 11"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        let where_from = scenes.where_from(&world, "pen/ink/amount")?;
        assert_eq!(where_from.value, 10);
        assert_eq!(where_from.lines[0], ("mods/two/scenes/main.add.toml".into(), 2, "values.power = 10".into()));
        Ok(())
    }

    #[test]
    fn a_partial_edit_keeps_the_other_fields_and_each_constants_last_writer() -> Result<()> {
        let base = Scenes::from_texts([
            ("values.toml", "paint = { amount = 1, strength = 7 }"),
            ("scenes/main.toml", "entities.pen.ink = '$paint'\nentities.brush.ink = '$paint'"),
            ("scenes/local.toml", "values.paint = { amount = 2, strength = 8 }\nentities.pencil.ink = '$paint'"),
        ]);
        let scenes = base.layered([
            layer("draw", "scenes/main.add.toml", "entities.pen.ink.amount = 12"),
            layer("write", "scenes/local.add.toml", "entities.pencil.ink.amount = 13"),
            layer("red", "values.add.toml", "paint.amount = 3"),
            layer("green", "values.add.toml", "paint.strength = 11"),
            layer("blue", "scenes/local.add.toml", "values.paint.strength = 10"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        scenes.load(&mut world, "local")?;
        for (field, value, layer) in [
            ("pen/ink/amount", 12, "draw"),
            ("pen/ink/strength", 11, "green"),
            ("brush/ink/amount", 3, "red"),
            ("brush/ink/strength", 11, "green"),
            ("pencil/ink/amount", 13, "write"),
            ("pencil/ink/strength", 10, "blue"),
        ] {
            let found = scenes.where_from(&world, field)?;
            assert_eq!(found.value, value, "{found}");
            assert!(found.lines[0].0.starts_with(&format!("mods/{layer}/")), "{found}");
        }
        Ok(())
    }

    #[test]
    fn a_partial_edit_keeps_the_order_of_entities_and_parts_in_a_constant() -> Result<()> {
        let stock = Scenes::from_texts([
            ("values.toml", "crew = { a = {}, b = { parts = { first = {}, second = { ink = { amount = 2 } } } } }"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let edited =
            stock.layered([layer("draw", "scenes/main.add.toml", "entities.b.parts.second.ink.amount = 2")])?;
        let (mut before, mut after) = (world(), world());
        stock.load(&mut before, "main")?;
        edited.load(&mut after, "main")?;
        for name in ["a", "b", "b.first", "b.second"] {
            assert_eq!(before.find(name), after.find(name), "{name}");
        }
        Ok(())
    }

    #[test]
    fn rewriting_constant_references_keeps_entity_and_part_declaration_order() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "first.ink.amount = 1\nsecond.ink.amount = 2"),
            ("prefabs/tip.toml", "parts.a = '$first'\nparts.b = '$second'"),
            (
                "scenes/main.toml",
                "entities.a = '$first'\nentities.b = '$second'\nentities.pen.prefab = 'tip'\n\
                 entities.pen.parts.a.parts.x = '$first'\nentities.pen.parts.a.parts.y = '$second'",
            ),
        ]);
        let edited = base.layered([
            layer("one", "scenes/main.add.toml", "entities.b = '$second'\nentities.pen.parts.a.parts.y = '$second'"),
            layer("one", "prefabs/tip.add.toml", "parts.b = '$second'"),
            layer("two", "scenes/main.add.toml", "entities.a = '$first'\nentities.pen.parts.a.parts.x = '$first'"),
            layer("two", "prefabs/tip.add.toml", "parts.a = '$first'"),
        ])?;
        let (mut before, mut after) = (world(), world());
        base.load(&mut before, "main")?;
        edited.load(&mut after, "main")?;
        assert_eq!(agentengine_reflect::save(&before), agentengine_reflect::save(&after));
        assert_eq!(base.hash(), edited.hash());
        Ok(())
    }

    #[test]
    fn a_whole_table_constant_tracks_the_writer_of_each_entity() -> Result<()> {
        let stock = Scenes::from_texts([
            ("values.toml", "crew.a.ink.amount = 1\ncrew.b.ink.amount = 2\ncrew.b.parts.cap.ink.amount = 3"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let scenes = stock.layered([
            layer("red", "values.add.toml", "crew.a.ink.amount = 11"),
            layer("gold", "values.add.toml", "crew.b.ink.amount = 22"),
            layer("blue", "values.add.toml", "crew.b.parts.cap.ink.amount = 33"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        for (name, amount, writer) in [("a", 11, "red"), ("b", 22, "gold"), ("b.cap", 33, "blue")] {
            let found = scenes.where_from(&world, &format!("{name}/ink/amount"))?;
            assert_eq!(found.value, amount);
            assert_eq!(found.lines[0].0, format!("mods/{writer}/values.add.toml"), "{found}");
        }
        Ok(())
    }

    #[test]
    fn vector_members_in_a_constant_point_to_the_writer_of_the_vector() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "pose.position = [1, 2, 3]\npose.scale = [1, 1, 1]"),
            ("scenes/main.toml", "entities.pen.transform = '$pose'"),
        ]);
        let move_it = layer("move", "values.add.toml", "pose.position = [4, 5, 6]");
        let grow = layer("grow", "values.add.toml", "# twice as wide\npose.scale = [2, 3, 4]");
        for edits in [[move_it.clone(), grow.clone()], [grow, move_it]] {
            let scenes = base.layered(edits)?;
            let mut world = world();
            scenes.load(&mut world, "main")?;
            let found = scenes.where_from(&world, "pen/transform/scale/x")?;
            assert_eq!(found.value.as_f64(), Some(2.));
            assert_eq!(found.lines[0], ("mods/grow/values.add.toml".into(), 2, "pose.scale = [2, 3, 4]".into()));
            let found = scenes.where_from(&world, "pen/transform/position/y")?;
            assert_eq!(found.lines[0], ("mods/move/values.add.toml".into(), 1, "pose.position = [4, 5, 6]".into()));
        }
        Ok(())
    }

    #[test]
    fn a_bad_field_in_a_whole_table_constant_points_to_its_own_writer() -> Result<()> {
        let base = Scenes::from_texts([
            (VALUES, "crew.a.ink.amount = 1\ncrew.b.ink.amount = 2"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let good = layer("red", "values.add.toml", "crew.a.ink.amount = 11");
        let bad = layer("gold", "values.add.toml", "# the second entity\ncrew.b.ink.amount = 'oops'");
        for edits in [[good.clone(), bad.clone()], [bad, good]] {
            let faults = base.layered(edits)?.check(world().types());
            let fault = faults.iter().find(|f| f.cause.contains("b/ink/amount")).unwrap();
            assert_eq!((fault.file.as_str(), fault.line), ("mods/gold/values.add.toml", 2), "{faults:?}");
        }
        Ok(())
    }

    #[test]
    fn prefab_faults_and_list_members_use_their_own_keys_inside_constants() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Set {
            pens: Vec<Ink>,
        }
        let base = Scenes::from_texts([
            (VALUES, "crew.a.ink.amount = 1\ncrew.b.ink.amount = 2"),
            ("scenes/main.toml", "entities = '$crew'"),
        ]);
        let first = layer("red", "values.add.toml", "crew.a.ink.amount = 11");
        let bad = layer("gold", "values.add.toml", "# missing\ncrew.b.prefab = 'missing'");
        let faults = base.layered([first.clone(), bad])?.check(world().types());
        let fault = faults.iter().find(|f| f.cause.contains("no prefab")).unwrap();
        assert_eq!((fault.file.as_str(), fault.line), ("mods/gold/values.add.toml", 2), "{faults:?}");

        let bad = layer("gold", "values.add.toml", "crew.b.at.ring = 3\ncrew.b.at.radius = 'wide'");
        let faults = base.layered([first.clone(), bad])?.check(world().types());
        let fault = faults.iter().find(|f| f.cause.contains("radius")).unwrap();
        assert_eq!((fault.file.as_str(), fault.line), ("mods/gold/values.add.toml", 2), "{faults:?}");

        let list = layer("gold", "values.add.toml", "[[crew.b.set.pens]]\namount = 5\n[[crew.b.set.pens]]\namount = 6");
        let scenes = base.layered([first, list])?;
        let mut types = world().types().clone();
        types.add::<Set>();
        let mut live = World::with_types(types);
        scenes.load(&mut live, "main")?;
        let found = scenes.where_from(&live, "b/set/pens/1/amount")?;
        assert_eq!(found.lines[0], ("mods/gold/values.add.toml".into(), 4, "amount = 6".into()));
        Ok(())
    }

    #[test]
    fn changing_one_field_preserves_a_component_reset_in_a_scene_and_a_prefab() -> Result<()> {
        let stock = Scenes::from_texts([
            ("prefabs/tip.toml", "ink = { amount = 4, strength = 7 }"),
            ("prefabs/clear.toml", "extends = 'tip'\nremove = ['ink']\nink.amount = 6"),
            (
                "scenes/main.toml",
                "[entities.pen]\nprefab = 'tip'\nremove = ['ink']\nink.amount = 9\n[entities.extra]\nprefab = 'clear'",
            ),
        ]);
        let scenes = stock.layered([
            layer("brush", "scenes/main.add.toml", "entities.pen.ink.amount = 12"),
            layer("brush", "prefabs/clear.add.toml", "ink.amount = 13"),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        for (name, amount) in [("pen", 12), ("extra", 13)] {
            let ink = world.get::<Ink>(world.find(name).unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), (amount, 0));
        }
        Ok(())
    }

    #[test]
    fn removing_or_replacing_one_patched_constant_keeps_its_neighbours() -> Result<()> {
        let base = Scenes::from_texts([
            ("values.toml", "paint = { amount = 1, strength = 7 }\nother = { amount = 2, strength = 8 }"),
            ("scenes/main.toml", "entities.a.ink = '$paint'\nentities.ab.ink = '$paint'\nentities.b.ink = '$paint'"),
        ]);
        let scenes = base.layered([
            layer(
                "draw",
                "scenes/main.add.toml",
                "entities.a.ink.amount = 10\nentities.ab.ink.amount = 20\nentities.b.ink.amount = 30",
            ),
            layer(
                "reset",
                "scenes/main.add.toml",
                "remove = ['a']\nentities.a.ink.amount = 11\nentities.b.ink = '$other'",
            ),
        ])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        for (name, expected) in [("a", (11, 0)), ("ab", (20, 7)), ("b", (2, 8))] {
            let ink = world.get::<Ink>(world.find(name).unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), expected);
        }
        Ok(())
    }

    #[test]
    fn patching_a_recreated_part_does_not_restore_its_inherited_fields() -> Result<()> {
        let stock = Scenes::from_texts([
            ("prefabs/tip.toml", "parts.cap.ink = { amount = 4, strength = 7 }"),
            ("scenes/main.toml", "[entities.pen]\nprefab = 'tip'\nremove = ['parts.cap']\nparts.cap.ink.amount = 9"),
        ]);
        let scenes =
            stock.layered([layer("brush", "scenes/main.add.toml", "entities.pen.parts.cap.ink.amount = 12")])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        let ink = world.get::<Ink>(world.find("pen.cap").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (12, 0));
        let strength = scenes.where_from(&world, "pen.cap/ink/strength")?;
        assert_eq!(strength.value, 0);
        assert!(strength.lines.iter().all(|(file, _, _)| file != "prefabs/tip.toml"), "{strength}");
        Ok(())
    }

    #[test]
    fn removals_clear_literal_and_inherited_definitions_and_a_later_layer_can_restore_them() -> Result<()> {
        let original = Scenes::from_texts([
            ("prefabs/tip.toml", "ink.amount = 1\nparts.cap.ink.amount = 3"),
            ("scenes/first.toml", "entities.paper.ink = { amount = 4, strength = 7 }"),
            (
                "scenes/main.toml",
                "include = ['first']\n[entities.pen]\nprefab = 'tip'\nink.amount = 6\nparts.cap.ink.amount = 8\n[entities.paper]\nink.amount = 9\n[entities.only]\nink.amount = 10",
            ),
        ]);
        let remove = layer(
            "one",
            "scenes/main.add.toml",
            "remove = ['paper']\nentities.pen.remove = ['ink', 'parts.cap']\nentities.only.remove = ['ink']",
        );
        let edited = original.layered([remove.clone()])?;
        let mut empty = world();
        edited.load(&mut empty, "main")?;
        assert!(empty.find("paper").is_none() && empty.find("pen.cap").is_none());
        for name in ["pen", "only"] {
            assert!(empty.get::<Ink>(empty.find(name).unwrap()).is_none());
        }
        let add_back = layer(
            "two",
            "scenes/main.add.toml",
            "entities.paper.ink.amount = 11\nentities.pen.ink.amount = 12\nentities.pen.parts.cap.ink.amount = 13",
        );
        let restored = original.layered([remove, add_back])?;
        let mut new = world();
        restored.load(&mut new, "main")?;
        for (name, amount) in [("paper", 11), ("pen", 12), ("pen.cap", 13)] {
            assert_eq!(new.get::<Ink>(new.find(name).unwrap()).unwrap().amount, amount);
        }
        assert_eq!(new.get::<Ink>(new.find("paper").unwrap()).unwrap().strength, 0);
        let origin = restored.where_from(&new, "paper/ink/strength")?;
        assert!(!origin.lines.iter().any(|(file, _, _)| file == "scenes/first.toml"), "{origin}");
        let invalid = original.layered([layer("one", "scenes/main.add.toml", "entities.pen.remove = ['unknown']")])?;
        assert!(invalid.load(&mut world(), "main").is_err());
        Ok(())
    }

    #[test]
    fn only_recreation_changes_the_legacy_scene_and_map_hashes() -> Result<()> {
        let base = Scenes::from_texts([
            ("scenes/first.toml", "entities.paper.ink = { amount = 4, strength = 7 }"),
            ("scenes/main.toml", "include = ['first']\nremove = []\nentities.paper.ink.amount = 9"),
            ("scenes/row/0_0.toml", "entities.pen.ink.amount = 2"),
            ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\nalways = ['main']\ncells = 'row/*'"),
        ]);
        let change = layer("two", "scenes/main.add.toml", "entities.paper.ink.amount = 11");
        let earlier = base.layered([change.clone()])?;
        let reset = base.layered([layer("one", "scenes/main.add.toml", "remove = ['paper']"), change])?;
        let types = world().types().clone();
        let hashes = |scenes: &Scenes| -> Result<_> { Ok((scenes.hash(), scenes.map(&types, "field")?.files_hash())) };
        // Captured before adding reset semantics. Existing saves and recordings
        // use these exact digests when no inherited entity has been reset.
        assert_eq!(hashes(&base)?, (5_578_067_488_972_134_288, 16_216_497_145_005_458_537));
        assert_eq!(hashes(&earlier)?, (6_897_428_335_116_496_547, 8_579_181_033_396_362_899));
        assert_eq!(earlier.text("scenes/main.toml"), reset.text("scenes/main.toml"));
        assert_ne!(hashes(&earlier)?.0, hashes(&reset)?.0);
        assert_ne!(hashes(&earlier)?.1, hashes(&reset)?.1);
        let further = reset.layered([layer("three", "prefabs/extra.toml", "ink.amount = 12")])?;
        let mut unchanged = further.map(&types, "field")?;
        assert_eq!(unchanged.files_hash(), hashes(&reset)?.1);
        let paper = unchanged.world.find("paper").unwrap();
        assert_eq!(unchanged.world.get::<Ink>(paper).unwrap().strength, 0);
        let edited = further.layered([layer("four", "scenes/main.add.toml", "entities.paper.ink.amount = 22")])?;
        unchanged = edited.map(&types, "field")?;
        let ink = unchanged.world.get::<Ink>(unchanged.world.find("paper").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (22, 0));
        let replacement =
            edited.layered([layer("five", "scenes/main.toml", base.text("scenes/main.toml").unwrap())])?;
        assert_eq!(replacement.map(&types, "field")?.files_hash(), hashes(&base)?.1);
        let mut map = earlier.map(&types, "field")?;
        let paper = map.world.find("paper").unwrap();
        assert_eq!(map.world.get::<Ink>(paper).unwrap().strength, 7);
        let (mut next, edits) = earlier.towards(&reset);
        assert!(!edits.is_empty());
        next.reload_map(&mut map, &edits).unwrap();
        assert_eq!(map.world.get::<Ink>(paper).unwrap().strength, 0);
        let (mut next, edits) = next.towards(&earlier);
        next.reload_map(&mut map, &edits).unwrap();
        assert_eq!(map.world.get::<Ink>(paper).unwrap().strength, 7);
        Ok(())
    }

    #[test]
    fn replacement_and_reload_preserve_gameplay_and_discard_bad_edits() -> Result<()> {
        let replaced = layer("one", "scenes/main.toml", "[entities.new]\nink = { amount = 4, strength = 8 }");
        let patch = |text| layer("two", "scenes/main.add.toml", text);
        let mut current = stock().layered([replaced.clone(), patch("entities.new.ink.strength = 10")])?;
        let mut world = world();
        current.load(&mut world, "main")?;
        let id = world.find("new").unwrap();
        assert!(world.find("pen").is_none());
        world.get_mut::<Ink>(id).unwrap().amount = 42;
        let before = current.hash();
        let bad = stock().layered([replaced.clone(), patch("entities.new.ink.strength = 'wrong'")])?;
        let (mut candidate, edits) = current.towards(&bad);
        assert!(candidate.reload(&mut world, &edits).is_err());
        assert_eq!(current.hash(), before);
        assert_eq!(world.get::<Ink>(id).unwrap().strength, 10);
        let next = stock().layered([replaced, patch("entities.new.ink.strength = 12")])?;
        let (mut candidate, edits) = current.towards(&next);
        candidate.reload(&mut world, &edits).unwrap();
        current = candidate;
        let ink = world.get::<Ink>(id).unwrap();
        assert_eq!((ink.amount, ink.strength), (42, 12));
        assert_ne!(current.hash(), before);
        assert_eq!(current.where_from(&world, "new/ink/strength")?.lines[0].0, "mods/two/scenes/main.add.toml");
        Ok(())
    }

    #[test]
    fn inspection_with_incomplete_types_cannot_change_provenance_or_hashes() -> Result<()> {
        let make = || stock().layered([layer("extra", "scenes/main.add.toml", "entities.bonus.ink.amount = 6")]);
        let cold = make()?;
        let inspected = make()?;
        inspected.clone().additions(&Types::new(), |_, _, _| {});
        let snapshot = |scenes: &Scenes| -> Result<_> {
            let mut world = world();
            scenes.load(&mut world, "main")?;
            assert!(world.source_stamp(world.find("bonus").unwrap()).is_some());
            let mut hash = StateHash::new();
            world.hash_state(&mut hash);
            Ok((hash.finish(), agentengine_reflect::save(&world)))
        };
        assert_eq!(snapshot(&cold)?, snapshot(&inspected)?);
        Ok(())
    }

    fn revision(stock: bool, amount: u32) -> Result<Scenes> {
        let text = if stock { "entities.pen.ink.amount = 1" } else { "" };
        Scenes::from_texts([("scenes/main.toml", text)]).layered([layer(
            "draw",
            "scenes/main.add.toml",
            &format!("entities.pen.ink.amount = {amount}"),
        )])
    }

    #[test]
    fn a_surviving_entity_follows_ownership_changes_on_each_reload() -> Result<()> {
        for first in [3, 2] {
            let mut hot = revision(true, 2)?;
            let mut live = world();
            hot.load(&mut live, "main")?;
            let pen = live.find("pen").unwrap();
            for (stock, amount) in [(false, first), (false, 4), (true, 5), (false, 6), (true, 6), (true, 7)] {
                let cold = revision(stock, amount)?;
                let (mut next, edits) = hot.towards(&cold);
                next.reload(&mut live, &edits).unwrap();
                hot = next;
                let mut fresh = world();
                cold.load(&mut fresh, "main")?;
                assert_eq!(live.find("pen"), Some(pen));
                assert_eq!(live.get::<Ink>(pen).unwrap().amount, amount);
                assert_eq!(agentengine_reflect::save(&live), agentengine_reflect::save(&fresh));
            }
        }
        Ok(())
    }

    fn unowned_pen(adopted: bool) -> Result<(Scenes, World, Entity)> {
        let hot = revision(false, 2)?;
        let mut live = world();
        hot.load(&mut live, "main")?;
        let mut pen = live.find("pen").unwrap();
        if adopted {
            assert!(live.despawn(pen));
            pen = live.spawn("pen");
            crate::adopt(&mut live, pen, "main")?;
        } else {
            // The old save format carried no proof of ownership.
            live.set_source_stamp(pen, None);
        }
        live.with(pen, Ink { amount: 37, strength: 3 });
        Ok((hot, live, pen))
    }

    #[test]
    fn repeated_layer_edits_keep_unstamped_and_replaced_instances() -> Result<()> {
        for adopted in [false, true] {
            let (mut hot, mut live, pen) = unowned_pen(adopted)?;
            let empty = Scenes::from_texts([("scenes/main.toml", "")]);
            let stock = Scenes::from_texts([("scenes/main.toml", "entities.pen.ink.amount = 5")]);
            for cold in [revision(false, 3)?, revision(false, 4)?, empty.clone(), stock, empty] {
                let (mut next, edits) = hot.towards(&cold);
                let changes = next.reload(&mut live, &edits).unwrap();
                if cold.sources.is_some() {
                    assert!(changes.is_empty() && live.protected_sources().next().is_none());
                }
                hot = next;
                assert_eq!(live.find("pen"), Some(pen));
                assert_eq!(live.get::<Ink>(pen).unwrap().amount, 37);
                assert_eq!(live.source_stamp(pen), None);
            }
        }
        Ok(())
    }

    #[test]
    fn ownership_changes_cannot_claim_a_replacement_or_an_unstamped_save() -> Result<()> {
        let stock = |text| Scenes::from_texts([("scenes/main.toml", text)]);
        for adopted in [true, false] {
            let (mut hot, mut live, pen) = unowned_pen(adopted)?;
            for cold in [
                revision(true, 2)?,
                revision(false, 2)?,
                stock(""),
                stock("entities.pen.ink.amount = 4"),
                stock("entities.pen.ink.amount = 5"),
                revision(false, 6)?,
                revision(true, 7)?,
                stock(""),
            ] {
                let (mut next, edits) = hot.towards(&cold);
                let before = agentengine_reflect::save(&live);
                let changes = next.reload(&mut live, &edits).unwrap();
                let saved = agentengine_reflect::save(&live);
                assert_eq!(changes.is_empty(), before == saved, "{changes:?}");
                assert_eq!(live.find("pen"), Some(pen));
                assert_eq!(live.get::<Ink>(pen).unwrap().amount, 37);
                assert_eq!(live.source_stamp(pen), None);
                assert!(live.protected_sources().eq([pen]));
                // Even a fresh receiver of the saved world must know whose pen this is.
                let reader = agentengine_reflect::Reader::strict().give(Arc::new(world().types().clone()));
                (live, _) = agentengine_reflect::load_with(&saved, reader)?;
                hot = cold;
            }
        }
        Ok(())
    }

    #[test]
    fn manual_prefab_replacements_do_not_belong_to_the_layer() -> Result<()> {
        let stock = Scenes::from_texts([("prefabs/tip.toml", "")]);
        let layered = stock.layered([layer(
            "draw",
            "prefabs/tip.add.toml",
            "parts.cap.ink.amount = 1\nparts.cap.parts.clip = {}\nparts.nib.ink.amount = 2",
        )])?;
        let mut live = world();
        let changes = agentengine_reflect::json!({
            "remove": ["parts.cap"],
            "parts": {
                "cap": {"ink": {"amount": 37}, "parts": {"clip": {}}},
                "nib": {"ink": {"amount": 38}}
            }
        });
        let pen = layered.spawn(&mut live, "tip", "pen", changes)?;
        let cap = live.find("pen.cap").unwrap();
        let clip = live.find("pen.cap.clip").unwrap();
        let nib = live.find("pen.nib").unwrap();
        // A save missing this layer should omit only the original part with a field override.
        for id in [cap, clip, nib] {
            let origin = live.get::<crate::Origin>(id).unwrap();
            assert_eq!(stock.missing_instance(&live, id, origin), id == nib);
        }
        let (mut next, edits) = layered.towards(&stock);
        next.reload(&mut live, &edits).unwrap();
        assert!(!live.contains(nib));
        assert_eq!(live.find("pen.cap"), Some(cap));
        assert_eq!(live.parent(cap), Some(pen));
        assert_eq!(live.parent(clip), Some(cap));
        assert_eq!(live.get::<Ink>(cap).unwrap().amount, 37);
        assert_eq!(live.source_stamp(cap), None);
        Ok(())
    }

    #[test]
    fn adopting_a_prefab_ends_the_protection_of_its_old_parts() -> Result<()> {
        let base = |tip| Scenes::from_texts([("scenes/main.toml", ""), ("prefabs/tip.toml", tip)]);
        let layered = base("").layered([layer("draw", "prefabs/tip.add.toml", "parts.cap.ink.amount = 1")])?;
        let mut live = world();
        layered.load(&mut live, "main")?;
        let pen = layered.spawn(&mut live, "tip", "pen", ())?;
        let cap = live.find("pen.cap").unwrap();
        let stale = !live.source_stamp(cap).unwrap();
        live.set_source_stamp(cap, Some(stale));
        let (mut next, edits) = layered.towards(&base("parts.cap.ink.amount = 2"));
        let changes = next.reload(&mut live, &edits).unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].path, "pen.cap/source_stamp");
        assert_eq!(changes[0].before, stale);
        assert_eq!(changes[1].path, "pen.cap/source_protected");
        assert_eq!(changes[1].after, true);
        assert_eq!(live.get::<Ink>(cap).unwrap().amount, 1);
        assert!(live.protected_sources().eq([cap]));
        crate::adopt(&mut live, pen, "main")?;
        assert!(live.protected_sources().next().is_none());
        assert_eq!(live.source_stamp(cap), None);
        let scene = |n| Edits::new().write("scenes/main.toml", format!("entities.pen.parts.cap.ink.amount = {n}"));
        next.reload(&mut live, &scene(3)).unwrap();
        next.reload(&mut live, &scene(4)).unwrap();
        assert_eq!(live.get::<Ink>(cap).unwrap().amount, 4);
        Ok(())
    }

    #[test]
    fn a_whole_file_can_change_ownership_without_changing_its_text() -> Result<()> {
        let files =
            [("scenes/main.toml", "entities.pen.ink.amount = 1"), ("prefabs/tip.toml", "parts.cap.ink.amount = 2")];
        let stock = Scenes::from_texts(files);
        let layered =
            Scenes::from_texts::<&str, &str>([]).layered(files.map(|(path, text)| layer("draw", path, text)))?;
        let load = |scenes: &Scenes| -> Result<_> {
            let mut live = world();
            scenes.load(&mut live, "main")?;
            scenes.spawn(&mut live, "tip", "spare", ())?;
            Ok(live)
        };
        let mut hot = stock.clone();
        let mut live = load(&stock)?;
        for cold in [&layered, &stock, &layered] {
            let (mut next, edits) = hot.towards(cold);
            assert!(!edits.is_empty());
            assert_eq!(next.reload(&mut live, &edits).unwrap().len(), 4);
            assert_eq!(agentengine_reflect::save(&live), agentengine_reflect::save(&load(cold)?));
            hot = next;
        }
        Ok(())
    }

    #[test]
    fn reload_preserves_an_adopted_replacement_after_a_round_trip() -> Result<()> {
        for order in [["main", "main"], ["main", "side"], ["side", "main"]] {
            let original = Scenes::from_texts([
                ("scenes/main.toml", "entities.pen.ink.amount = 5"),
                ("scenes/side.toml", "entities.paper.ink.amount = 6"),
            ]);
            let parent = if order[0] == order[1] { "main" } else { "side" };
            let current = original.layered([
                layer("extra", "scenes/main.add.toml", "entities.bonus.ink.amount = 1"),
                layer("extra", &format!("scenes/{parent}.add.toml"), "entities.temporary.ink.amount = 2"),
            ])?;
            let mut world = world();
            current.load(&mut world, order[0])?;
            if order[0] != order[1] {
                current.load(&mut world, order[1])?;
            }
            let bonus = world.find("bonus").unwrap();
            let temporary = world.find("temporary").unwrap();
            assert!(world.despawn(bonus));
            let adopted = world.spawn("bonus");
            assert_eq!(adopted.index(), bonus.index());
            assert_ne!(adopted, bonus);
            crate::adopt(&mut world, adopted, "main")?;
            world.with(adopted, Ink { amount: 37, strength: 3 });
            world.attach(adopted, Some(temporary))?;
            assert!(world.source_stamp(adopted).is_none());
            let reader = agentengine_reflect::Reader::strict().give(Arc::new(world.types().clone()));
            let (mut world, _) = agentengine_reflect::load_with::<World>(&agentengine_reflect::save(&world), reader)?;
            let (mut next, edits) = current.towards(&original);
            next.reload(&mut world, &edits).unwrap();
            assert!(!world.contains(temporary));
            assert_eq!(world.find("bonus"), Some(adopted));
            assert_eq!(world.parent(adopted), None);
            assert_eq!(world.get::<Ink>(adopted).unwrap().amount, 37);
        }
        Ok(())
    }

    #[test]
    fn protected_hierarchies_keep_their_attachments_in_either_spawn_order() -> Result<()> {
        let stock = Scenes::from_texts([("scenes/main.toml", "")]);
        let current = stock.layered([layer(
            "draw",
            "scenes/main.add.toml",
            "entities.temporary = {}\nentities.pen = {}\nentities.cap = {}",
        )])?;
        for (order, indirect) in [(["cap", "pen"], false), (["pen", "cap"], false), (["cap", "pen"], true)] {
            let mut live = world();
            current.load(&mut live, "main")?;
            let temporary = live.find("temporary").unwrap();
            for name in order {
                assert!(live.despawn(live.find(name).unwrap()));
            }
            for name in order {
                let replacement = live.spawn(name);
                crate::adopt(&mut live, replacement, "main")?;
            }
            let pen = live.find("pen").unwrap();
            let cap = live.find("cap").unwrap();
            let parent = if indirect {
                let holder = live.spawn("holder");
                live.attach(holder, Some(pen))?;
                holder
            } else {
                pen
            };
            live.attach(cap, Some(parent))?;
            live.attach(pen, Some(temporary))?;
            let (mut next, edits) = current.towards(&stock);
            next.reload(&mut live, &edits).unwrap();
            assert!(!live.contains(temporary));
            assert!(live.contains(pen));
            assert_eq!(live.parent(pen), None);
            assert_eq!(live.parent(cap), Some(parent), "{order:?}");
            if indirect {
                assert_eq!(live.parent(parent), Some(pen));
            }
        }
        Ok(())
    }

    #[test]
    fn a_bad_field_points_to_the_file_that_supplied_it() -> Result<()> {
        let scenes = stock().layered([
            layer("first", "scenes/main.add.toml", "entities.pen.ink.amount = 12"),
            layer("last", "scenes/main.add.toml", "# in the last layer\n[entities.pen]\nunknown = {}"),
        ])?;
        let faults = scenes.check(world().types());
        assert!(
            faults
                .iter()
                .any(|f| f.file == "mods/last/scenes/main.add.toml" && f.line == 3 && f.cause.contains("unknown")),
            "{faults:?}"
        );
        Ok(())
    }

    #[test]
    fn the_entity_limit_includes_the_parts_of_every_copy() -> Result<()> {
        let parts = "[parts.a]\n[parts.b]\n[parts.c]\n[parts.d]\n[parts.e]";
        let scene = "[entities.group]\nprefab = 'several'\nat = { ring = 20000, radius = 1 }";
        let scenes = stock()
            .layered([layer("lots", "prefabs/several.toml", parts), layer("lots", "scenes/copies.toml", scene)])?;
        let faults = scenes.check(world().types());
        assert!(faults.iter().any(|f| f.cause.contains("100000") && f.file.contains("copies.toml")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn placements_and_prefab_embeddings_spend_the_same_allowance_before_cloning() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Label>();
        let values = layer("big", "values.toml", &format!("label = '{}'", "x".repeat(4096)));
        let direct = layer(
            "big",
            "scenes/direct.toml",
            "[entities.sign]\nlabel.text = '$label'\nat = { ring = 40, radius = 1 }",
        );
        let prefab = layer("big", "prefabs/sign.toml", "label.text = '$label'");
        let placed =
            layer("big", "scenes/placed.toml", "[entities.sign]\nprefab = 'sign'\nat = { ring = 40, radius = 1 }");
        let many = (0..40).map(|n| format!("entities.sign{n}.prefab = 'sign'")).collect::<Vec<_>>().join("\n");
        let many = layer("big", "scenes/many.toml", &many);
        let stock = Scenes::from_texts([("values.toml", "label = 'a'")]);
        for changes in [
            vec![values.clone(), direct.clone()],
            vec![values.clone(), prefab.clone(), placed.clone()],
            vec![values.clone(), prefab.clone(), many],
        ] {
            let scenes = stock.layered_bounded(changes, &mut (96 << 10))?;
            let faults = scenes.check(&types);
            assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        }
        let scenes = stock.layered_bounded([values.clone(), direct.clone()], &mut (256 << 10))?;
        for _ in 0..3 {
            let faults = scenes.check(&types);
            assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        }
        let both = stock.layered_bounded([values, direct, prefab, placed], &mut (256 << 10))?;
        let faults = both.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn a_drawing_must_fit_before_computing_the_positions() -> Result<()> {
        // Even below the pattern limit, the copies must fit the remaining allowance.
        let drawing = format!("entities.paper.at = {{ letter = 'p', rows = '{}' }}", "p".repeat(10_000));
        let base = Scenes::from_texts([("scenes/main.toml", drawing)]);
        let set = base.layered_bounded([layer("a", "scenes/other.toml", "")], &mut (32 << 10))?;
        let faults = set.check(world().types());
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn placed_names_count_on_the_piece_and_in_the_index() -> Result<()> {
        let drawing = format!("entities.{}.at = {{ ring = 100, radius = 2 }}", "p".repeat(1024));
        let base = Scenes::from_texts([("scenes/main.toml", drawing)]);
        let set = base.layered_bounded([layer("a", "scenes/other.toml", "")], &mut (160 << 10))?;
        let faults = set.check(world().types());
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn names_for_provenance_fit_alongside_the_template_and_index() -> Result<()> {
        let long = "p".repeat(1024);
        let added = layer("a", "scenes/extra.toml", &format!("entities.{long}.at = {{ ring = 100, radius = 2 }}"));
        let small = stock().layered_bounded([added.clone()], &mut (256 << 10))?;
        let types = world().types().clone();
        let faults = small.check(&types);
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        small.additions(&types, |path, _, _| assert_ne!(path, "scenes/extra.toml"));
        let ample = stock().layered_bounded([added], &mut (512 << 10))?;
        assert!(ample.check(&types).iter().all(crate::is_warning));
        let template = ample.template_in(&types, "scenes/extra.toml", &[]).unwrap();
        let pieces = template.pieces.iter().map(|piece| piece.name.len()).sum::<usize>();
        let index = template.by_name.keys().map(String::len).sum::<usize>();
        let mut provenance = 0;
        ample.additions(&types, |_, _, names| provenance += names.iter().map(String::len).sum::<usize>());
        assert_eq!((pieces, index, provenance), (102_692, 102_692, 102_692));
        Ok(())
    }

    #[test]
    fn editing_an_untouched_scene_does_not_make_its_entities_belong_to_a_layer() -> Result<()> {
        let path = "scenes/main.toml";
        let open =
            |text| Scenes::from_texts([(path, text)]).layered([layer("a", "prefabs/tip.toml", "ink.amount = 3")]);
        let mut hot = open("")?;
        let text = "entities.pen.ink.amount = 4";
        let cold = open(text)?;
        hot.reload(&mut world(), &Edits::new().write(path, text)).unwrap();
        let snapshot = |scenes: &Scenes| -> Result<_> {
            let mut world = world();
            scenes.load(&mut world, "main")?;
            scenes.additions(world.types(), |file, _, names| assert_ne!(file, path, "{names:?}"));
            assert!(world.source_stamp(world.find("pen").unwrap()).is_none());
            let mut hash = StateHash::new();
            world.hash_state(&mut hash);
            Ok((hash.finish(), agentengine_reflect::save(&world)))
        };
        assert_eq!(snapshot(&hot)?, snapshot(&cold)?);
        let patched = hot.layered([layer("b", "scenes/main.add.toml", "entities.brush.ink.amount = 5")])?;
        let mut current = world();
        patched.load(&mut current, "main")?;
        assert!(current.source_stamp(current.find("pen").unwrap()).is_none());
        assert!(current.source_stamp(current.find("brush").unwrap()).is_some());
        Ok(())
    }

    #[test]
    fn editing_stock_values_only_attributes_parts_supplied_by_the_layer() -> Result<()> {
        let stock = Scenes::from_texts([
            (VALUES, "crew = {}"),
            ("scenes/main.toml", "entities = '$crew'"),
            ("prefabs/tip.toml", "ink.amount = 4"),
        ]);
        let mut scenes = stock.layered([layer("blue", "prefabs/tip.add.toml", "parts.cap = {}")])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        scenes.reload(&mut world, &Edits::new().write(VALUES, "crew.pen.prefab = 'tip'")).unwrap();
        assert!(world.source_stamp(world.find("pen").unwrap()).is_none());
        assert!(world.source_stamp(world.find("pen.cap").unwrap()).is_some());
        Ok(())
    }

    #[test]
    fn a_later_layer_preserves_direct_reloads_and_deletions() -> Result<()> {
        let base = Scenes::from_texts([("scenes/main.toml", "entities.a = {}")]);
        let mut set = base.layered([
            layer("a", "scenes/other.toml", "entities.c = {}"),
            layer("a", "scenes/extra.toml", "entities.d = {}"),
            layer("a", "scenes/drop.toml", "entities.e = {}"),
        ])?;
        let edits = Edits::new()
            .write("scenes/main.toml", "entities.b = {}")
            .write("scenes/extra.toml", "entities.f = {}")
            .delete("scenes/drop.toml");
        set.reload(&mut world(), &edits).unwrap();
        let original = set.hash();
        assert!(set.reload(&mut world(), &Edits::new().write("scenes/main.toml", "[broken")).is_err());
        let same = set.layered([])?;
        assert_eq!(same.hash(), original);
        let next = same.layered([layer("b", "scenes/extra.add.toml", "entities.f.ink.amount = 4")])?;
        let mut current = world();
        next.load(&mut current, "main")?;
        next.load(&mut current, "other")?;
        next.load(&mut current, "extra")?;
        assert!(current.find("b").is_some() && current.find("c").is_some());
        assert_eq!(current.get::<Ink>(current.find("f").unwrap()).unwrap().amount, 4);
        assert!(next.text("scenes/drop.toml").is_none());
        Ok(())
    }

    #[test]
    fn editing_a_resolved_removal_preserves_its_meaning_across_layers() -> Result<()> {
        let path = "scenes/main.toml";
        let mut set = stock().layered([layer(
            "a",
            "scenes/main.add.toml",
            "remove = ['spare']\nentities.extra.ink.amount = 2",
        )])?;
        let types = world().types().clone();
        for i in 0..3 {
            let text = format!("# note {i}\n{}\n# edited\n", set.text(path).unwrap());
            set.reload(&mut world(), &Edits::new().write(path, text.clone())).unwrap();
            set = set.layered([])?.layered([])?;
            assert_eq!(set.text(path), Some(text.as_str()));
            let mut current = world();
            set.load(&mut current, "main")?;
            assert!(current.find("spare").is_none());
            assert!(set.introduced(&types).unwrap().files[path].names.contains("extra"));
        }
        let text = set.text(path).unwrap().replace("amount = 2", "amount = 5");
        set.reload(&mut world(), &Edits::new().write(path, text)).unwrap();
        let next = set.layered([layer("b", "scenes/main.add.toml", "entities.extra.ink.strength = 9")])?;
        let mut current = world();
        next.load(&mut current, "main")?;
        let ink = current.get::<Ink>(current.find("extra").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (5, 9));
        assert!(current.find("spare").is_none());
        assert!(set.layered_bounded::<&str>([], &mut 16).is_err());
        let stale = Edits::new().write(path, "remove = ['unknown']");
        assert!(set.reload(&mut world(), &stale).is_err());
        let replacement = set.layered([layer("c", path, "remove = ['spare']")])?;
        assert!(replacement.load(&mut world(), "main").is_err());
        // Dropping a removal must not allow a subsequent invalid removal.
        set.reload(&mut world(), &Edits::new().write(path, "entities.extra.ink.amount = 4")).unwrap();
        let invalid = Edits::new().write(path, "remove = ['spare']");
        assert!(set.reload(&mut world(), &invalid).is_err());
        Ok(())
    }

    #[test]
    fn effective_edits_preserve_resets_of_inherited_entities_and_nested_fields() -> Result<()> {
        let path = "scenes/main.toml";
        let base = Scenes::from_texts([
            ("scenes/first.toml", "entities.pen.ink = { amount = 1, strength = 3 }"),
            (path, "include = ['first']\nentities.pen.ink.amount = 4\nentities.other.ink.amount = 2"),
        ]);
        let mut set = base.layered([
            layer("a", "scenes/main.add.toml", "remove = ['pen']\nentities.other.remove = ['ink']"),
            layer("b", "scenes/main.add.toml", "entities.pen.ink.amount = 11"),
        ])?;
        let hash = set.hash();
        let text = format!("\n# header\n{}", set.text(path).unwrap());
        set.reload(&mut world(), &Edits::new().write(path, text.clone())).unwrap();
        assert_eq!(set.hash(), hash);
        set = set.layered([])?.layered([])?;
        set.reload(&mut world(), &Edits::new().write(path, text.replace("amount = 11", "amount = 12"))).unwrap();
        let mut current = world();
        set.layered([])?.load(&mut current, "main")?;
        let pen = current.get::<Ink>(current.find("pen").unwrap()).unwrap();
        assert_eq!((pen.amount, pen.strength), (12, 0));
        assert!(current.get::<Ink>(current.find("other").unwrap()).is_none());
        Ok(())
    }

    #[test]
    fn an_include_can_arrive_after_the_reset_and_an_effective_edit() -> Result<()> {
        let path = "scenes/main.toml";
        let base = Scenes::from_texts([
            ("scenes/first.toml", "entities.pen.ink = { amount = 1, strength = 3 }"),
            (path, "entities.pen.ink.amount = 4"),
        ]);
        let mut edited = base.layered([
            layer("a", "scenes/main.add.toml", "remove = 'pen'"),
            layer("b", "scenes/main.add.toml", "entities.pen.ink.amount = 11"),
        ])?;
        let include = layer("c", "scenes/main.add.toml", "include = 'first'");
        let expected = edited.layered([include.clone()])?;
        let text = format!("# before the first include\n{}", edited.text(path).unwrap());
        edited.reload(&mut world(), &Edits::new().write(path, text)).unwrap();
        assert!(edited.recreated(path).is_none());
        let next = edited.layered([])?.layered([include])?;
        assert_eq!(next.hash(), expected.hash());
        let mut current = world();
        next.load(&mut current, "main")?;
        let pen = current.get::<Ink>(current.find("pen").unwrap()).unwrap();
        assert_eq!((pen.amount, pen.strength), (11, 0));
        Ok(())
    }

    #[test]
    fn effective_removals_can_switch_between_single_names_and_lists() -> Result<()> {
        let path = "scenes/main.toml";
        let mut set = stock().layered([layer("a", "scenes/main.add.toml", "remove = ['spare']")])?;
        for removal in ["'spare'", "['spare']", "'spare'"] {
            let text = format!("remove = {removal}\n[entities.pen]\nprefab = 'tip'");
            set.reload(&mut world(), &Edits::new().write(path, text)).unwrap();
            set = set.layered([])?;
            let mut current = world();
            set.load(&mut current, "main")?;
            assert!(current.find("spare").is_none() && current.find("pen").is_some());
        }
        let mut nested = stock().layered([layer("a", "scenes/main.add.toml", "entities.spare.remove = 'ink'")])?;
        let text = "entities.spare.remove = 'ink'\nentities.pen.prefab = 'tip'";
        nested.reload(&mut world(), &Edits::new().write(path, text)).unwrap();
        let mut current = world();
        nested.layered([])?.load(&mut current, "main")?;
        assert!(current.get::<Ink>(current.find("spare").unwrap()).is_none());
        Ok(())
    }

    #[test]
    fn a_direct_map_reload_rechecks_partial_edits_of_shared_constants() -> Result<()> {
        let base = Scenes::from_texts([
            ("values.toml", "paint = { amount = 1, strength = 3 }"),
            ("scenes/row/0_0.toml", "entities.pen.ink = '$paint'"),
            ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\ncells = 'row/*'"),
        ]);
        let patch = layer("draw", "scenes/row/0_0.add.toml", "entities.pen.ink.amount = 7");
        let mut scenes = base.layered([patch])?;
        let mut world = world();
        let mut map = scenes.map(world.types(), "field")?;
        let before = map.files_hash();
        let path = "scenes/row/0_0.toml";
        for i in 0..2 {
            let text = format!("# note {i}\n{}\n# after\n", scenes.text(path).unwrap());
            assert!(scenes.reload_map(&mut map, &Edits::new().write(path, text.clone())).unwrap().is_empty());
            scenes = scenes.layered([])?;
            assert_eq!(scenes.text(path), Some(text.as_str()));
            assert_eq!(map.files_hash(), before);
        }
        let mut direct = scenes.clone();
        let text = direct.text(path).unwrap().replace("strength = 3", "strength = 13");
        assert_ne!(direct.text(path), Some(text.as_str()));
        direct.reload(&mut world, &Edits::new().write(path, text)).unwrap();
        let edits = Edits::new().write("values.toml", "paint = { amount = 2, strength = 8 }");
        direct.reload(&mut world, &edits).unwrap();
        let mut revised = World::with_types(world.types().clone());
        direct.layered([])?.load(&mut revised, "row/0_0")?;
        let ink = revised.get::<Ink>(revised.find("pen").unwrap()).unwrap();
        assert_eq!((ink.amount, ink.strength), (7, 13));
        scenes.reload_map(&mut map, &edits).unwrap();
        assert_ne!(before, map.files_hash());
        let again = scenes.layered([])?;
        assert_eq!(map.files_hash(), again.map(world.types(), "field")?.files_hash());
        again.load(&mut world, "row/0_0")?;
        let pen = world.get::<Ink>(world.find("pen").unwrap()).unwrap();
        assert_eq!((pen.amount, pen.strength), (7, 8));
        Ok(())
    }

    #[test]
    fn overrides_refuse_patterns_before_reading_their_positions() -> Result<()> {
        let base = Scenes::from_texts([
            ("scenes/main.toml", "include = ['first']"),
            ("scenes/first.toml", "entities.paper.ink.amount = 9"),
        ]);
        for pattern in [
            "ring = 20000, radius = 3",
            "ring = 20000",
            "ring = 20001, radius = 3",
            "ring = 20000, radius = 3, letter = 'x'",
            "scatter = 20000, letter = 'x', rows = 'x'",
        ] {
            let patch = layer("a", "scenes/main.add.toml", &format!("entities.paper.at = {{ {pattern} }}"));
            let set = base.layered_bounded([patch], &mut (32 << 10))?;
            let faults = set.check(world().types());
            assert!(faults.iter().any(|fault| fault.cause.contains("only one place")), "{faults:?}");
        }
        Ok(())
    }

    #[test]
    fn warm_map_templates_cannot_bypass_a_new_allowance() -> Result<()> {
        let base = Scenes::from_texts([
            ("scenes/row/0_0.toml", "entities.pen.at = { ring = 100, radius = 2, center = [4, 0, 4] }"),
            ("maps/field.toml", "cell = 100\nnear = 1\nahead = 1\ncells = 'row/*'"),
        ]);
        let types = world().types().clone();
        let mut map = base.map(&types, "field")?;
        let small = base.layered_bounded([layer("a", "prefabs/extra.toml", "ink.amount = 1")], &mut (32 << 10))?;
        let (mut before, edits) = base.towards(&small);
        let faults = before.reload_map(&mut map, &edits).unwrap_err();
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        assert!(small.check(&types).iter().any(|fault| fault.cause.contains("budget")));
        let wide = base.layered_bounded([layer("a", "prefabs/extra.toml", "ink.amount = 1")], &mut (192 << 10))?;
        let mut map = wide.map(&types, "field")?;
        let (mut before, edits) = wide.towards(&small);
        assert!(edits.is_empty());
        assert!(before.reload_map(&mut map, &edits).is_err());
        Ok(())
    }

    #[test]
    fn repeated_part_prefixes_count_before_the_parts_are_created() -> Result<()> {
        let mut text = format!("[entities.{}.parts]\n", "p".repeat(1024));
        for i in 0..160 {
            text.push_str(&format!("part{i} = {{}}\n"));
        }
        let base = Scenes::from_texts([("scenes/main.toml", text)]);
        let check = |mut limit| -> Result<_> {
            let set = base.layered_bounded([layer("a", "scenes/other.toml", "")], &mut limit)?;
            Ok(set.check(world().types()))
        };
        let faults = check(96 << 10)?;
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        assert!(check(2 << 20)?.iter().all(crate::is_warning));
        Ok(())
    }

    #[test]
    fn repeated_prefab_requirements_are_charged_before_embedding() -> Result<()> {
        let base = Scenes::from_texts([("prefabs/sign.toml", format!("needs = ['{}']", "x".repeat(4096)))]);
        let check = |mut limit| -> Result<_> {
            let many = (0..40).map(|i| layer("a", &format!("scenes/side{i}.toml"), "entities.paper.prefab = 'sign'"));
            let set = base.layered_bounded(many, &mut limit)?;
            Ok(set.check(world().types()))
        };
        let faults = check(128 << 10)?;
        assert!(faults.iter().any(|fault| fault.cause.contains("budget")), "{faults:?}");
        assert!(check(512 << 10)?.iter().all(crate::is_warning));
        Ok(())
    }

    #[test]
    fn wildcard_includes_charge_the_names_of_the_files_they_match() -> Result<()> {
        let base = Scenes::from_texts((0..40).map(|i| (format!("scenes/row/{}{i:02}.toml", "x".repeat(220)), "")));
        let make = |mut limit| {
            let layers = (0..40).map(|i| layer("a", &format!("scenes/side{i}.toml"), "include = 'row/*'"));
            base.layered_bounded(layers, &mut limit)
        };
        let types = world().types().clone();
        let faults = make(320 << 10)?.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        let ample = make(4 << 20)?;
        assert!(ample.check(&types).iter().all(crate::is_warning));
        let mut count = 0;
        ample.additions(&types, |_, inputs, _| {
            assert_eq!(inputs.len(), 41);
            count += 1;
        });
        assert_eq!(count, 40);
        Ok(())
    }

    #[test]
    fn the_budget_counts_the_values_of_every_part_a_maker_generates() -> Result<()> {
        use agentengine_world::{Maker, Parts};
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        #[derive(Clone, Reflect, Component)]
        struct Press {
            text: String,
        }
        impl Maker for Press {
            fn make(&self, parts: &mut Parts) {
                for i in 0..8 {
                    parts.add(format!("page{i}"), agentengine_reflect::json!({"label": {"text": self.text}}), "text");
                }
            }
        }
        let text = "x".repeat(4096);
        let base = Scenes::from_texts([("scenes/main.toml", format!("entities.book.press.text = '{text}'"))]);
        let make = |mut limit| base.layered_bounded([layer("a", "scenes/extra.toml", "")], &mut limit);
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Label>().add_maker::<Press>();
        let faults = make(16 << 10)?.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        let mut world = World::with_types(types);
        make(128 << 10)?.load(&mut world, "main")?;
        for i in 0..8 {
            let page = world.find(&format!("book.page{i}")).unwrap();
            assert_eq!(world.get::<Label>(page).unwrap().text, text);
        }
        Ok(())
    }

    #[test]
    fn a_cached_template_uses_the_registered_component_type_even_under_the_same_name() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        #[component(name = "ink")]
        struct OtherInk {
            amount: String,
        }
        let base = Scenes::from_texts([("scenes/main.toml", "entities.pen.ink.amount = 1")]);
        let set = base.layered([layer("draw", "scenes/main.add.toml", "entities.pen.ink.amount = 7")])?;
        let mut other = Types::new();
        crate::types(&mut other);
        other.add::<OtherInk>();
        let types = world().types().clone();
        let visit = |types| set.visit_components(types, "scenes/main.toml", |_| {});
        visit(&types)?;
        assert!(visit(&other).is_err());
        visit(&types)?;
        assert!(set.check(&other).iter().any(|f| !crate::is_warning(f)));
        visit(&types)?;
        Ok(())
    }

    #[test]
    fn inspecting_an_alternative_maker_cannot_spend_a_later_builds_allowance() -> Result<()> {
        use agentengine_world::{Maker, Parts};
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        #[derive(Clone, Reflect, Component)]
        struct Press {
            enabled: bool,
        }
        impl Maker for Press {
            fn make(&self, parts: &mut Parts) {
                if self.enabled {
                    parts.add("page", agentengine_reflect::json!({"prefab": "large"}), "enabled");
                }
            }
        }
        let base = Scenes::from_texts([
            ("prefabs/large.toml", format!("label.text = '{}'", "x".repeat(8192))),
            ("scenes/a.toml", "entities.paper.press.enabled = true".to_string()),
            ("scenes/b.toml", "entities.book.prefab = 'large'".to_string()),
        ]);
        let make = || base.layered_bounded([layer("a", "scenes/extra.toml", "")], &mut (16 << 10));
        let mut plain = Types::new();
        plain.add::<Label>().add::<Press>();
        let mut maker = Types::new();
        maker.add::<Label>().add_maker::<Press>();
        let cold = make()?;
        assert!(cold.check(&plain).iter().all(crate::is_warning));
        let seen = make()?;
        seen.clone().additions(&maker, |_, _, _| {});
        assert!(seen.clone().check(&maker).iter().any(|f| f.cause.contains("budget")));
        let faults = seen.check(&plain);
        assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        // The cache the clone inherits is still part of its own allowance,
        // even if it never builds the first scene again.
        let warm = make()?;
        warm.visit_components(&plain, "scenes/b.toml", |_| {})?;
        warm.visit_components(&plain, "scenes/a.toml", |_| {})?;
        let fault = warm.clone().visit_components(&maker, "scenes/a.toml", |_| {}).unwrap_err();
        assert!(fault.cause.contains("budget"), "{fault}");
        assert!(warm.check(&plain).iter().all(crate::is_warning));
        let ample = base.layered_bounded([layer("a", "scenes/extra.toml", "")], &mut (128 << 10))?;
        let labels = |set: &Scenes, types: &Types| -> Result<_> {
            let mut labels = Vec::new();
            set.visit_components(types, "scenes/a.toml", |part| {
                if part.name() == "label" {
                    labels.push(part.item().to_value()["text"].clone());
                }
            })?;
            Ok(labels)
        };
        assert!(labels(&ample, &plain)?.is_empty());
        let copy = ample.clone();
        assert_eq!(labels(&copy, &maker)?, [Value::String("x".repeat(8192))]);
        assert!(labels(&copy, &plain)?.is_empty());
        assert!(labels(&ample, &plain)?.is_empty());
        // The ordinary acceptance check must still enforce the aggregate allowance.
        assert!(make()?.check(&maker).iter().any(|f| f.cause.contains("budget")));
        Ok(())
    }

    #[test]
    fn includes_and_whole_list_overrides_spend_the_budget_before_materializing() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Label {
            text: String,
        }
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Label>();
        let base = Scenes::from_texts([(
            "scenes/base.toml",
            "[entities.sign]\nlabel.text = 'short'\nat = { ring = 40, radius = 1 }",
        )]);
        let values = layer("big", "values.toml", &format!("label = '{}'", "x".repeat(4096)));
        let all = layer("big", "scenes/main.toml", "include = ['base']\nentities.sign.label.text = '$label'");
        let scenes = base.layered_bounded([values, all], &mut (128 << 10))?;
        let faults = scenes.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");

        let base =
            Scenes::from_texts([("scenes/base.toml", format!("entities.sign.label.text = '{}'", "x".repeat(4096)))]);
        let many = (0..40).map(|n| layer("big", &format!("scenes/side{n}.toml"), "include = ['base']"));
        let scenes = base.layered_bounded(many, &mut (128 << 10))?;
        let faults = scenes.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        Ok(())
    }

    #[test]
    fn resolved_entity_names_do_not_fit_just_because_their_handles_fit() -> Result<()> {
        #[derive(Clone, Reflect, Component)]
        struct Hunts(Entity);
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Hunts>();
        let text = format!(
            "values.target = '{}'\nneeds = ['$target']\n[entities.hunter]\nhunts = '$target'\nat = {{ ring = 40, radius = 1 }}",
            "x".repeat(4096)
        );
        let make = |mut limit| stock().layered_bounded([layer("hunt", "scenes/chase.toml", &text)], &mut limit);
        types.add::<Ink>();
        let faults = make(96 << 10)?.check(&types);
        assert!(faults.iter().any(|f| f.cause.contains("budget")), "{faults:?}");
        let faults = make(512 << 10)?.check(&types);
        assert!(faults.iter().all(crate::is_warning), "{faults:?}");
        Ok(())
    }

    #[test]
    fn prefab_depth_is_the_same_before_and_after_visiting_descendants() -> Result<()> {
        let make = || {
            let files = (0..=64).map(|i| {
                let text = if i < 64 { format!("extends = 'p{:02}'", i + 1) } else { "ink.amount = 1".into() };
                layer("chain", &format!("prefabs/p{i:02}.toml"), &text)
            });
            stock().layered(files)
        };
        let world = world();
        for warm in [false, true] {
            let scenes = make()?;
            let visit = |name: &str| scenes.visit_components(world.types(), &format!("prefabs/{name}.toml"), |_| {});
            if warm {
                visit("p01")?;
            }
            let fault = visit("p00").unwrap_err();
            assert!(fault.cause.contains("64 nested prefabs"), "{fault:?}");
            visit("p01")?;
        }
        Ok(())
    }

    #[test]
    fn an_aggregate_budget_bounds_shared_and_local_copies_before_they_expand() -> Result<()> {
        let large = format!("{{ amount = 1, words = '{}' }}", "x".repeat(4096));
        let fields = (0..12).map(|i| format!("entities.pen{i}.ink = '$big'")).collect::<Vec<_>>().join("\n");
        let original = Scenes::from_texts([("scenes/main.toml", fields.clone()), ("values.toml", "big = 4".into())]);
        let shared = layer("blue", "values.toml", &format!("big = {large}"));
        let mut left = 24 << 10;
        let fault = original.layered_bounded([shared.clone()], &mut left).err().unwrap();
        assert!(fault.cause.contains("budget"));
        assert_eq!(fault.file, "scenes/main.toml");
        let file = format!("values.big = {large}\n{fields}");
        let local = layer("blue", "scenes/new.toml", &file);
        let fault = original.layered_bounded([local.clone()], &mut (24 << 10)).err().unwrap();
        assert!(fault.cause.contains("budget"));
        let mut left = 128 << 10;
        original.layered_bounded([local.clone()], &mut left)?;
        assert!(left < (128 - 12 * 4) << 10);
        // Two individually affordable scenes must also fit together.
        let next = layer("blue", "scenes/next.toml", &file);
        let mut almost = 2 * ((128 << 10) - left) - 1;
        assert!(original.layered_bounded([local, next], &mut almost).is_err());
        let mut document = Overlay::new("tune.toml", Some("price = 1".into()));
        assert!(document.put_bounded("one", "tune.add.toml", "price = 2", &mut 12).is_err());
        assert_eq!(document.finish().0.as_deref(), Some("price = 1"));
        Ok(())
    }

    #[test]
    fn a_reset_precedes_inheritance_from_a_structured_constant() -> Result<()> {
        let original = Scenes::from_texts([
            (
                "values.toml",
                "drawing = { ink = { amount = 4, strength = 7 }, parts = { cap = { ink = { amount = 6, strength = 9 } } } }",
            ),
            ("scenes/main.toml", "entities.pen = '$drawing'"),
        ]);
        let erase = layer(
            "erase",
            "scenes/main.add.toml",
            "entities.pen.remove = ['ink']\nentities.pen.parts.cap.remove = 'ink'",
        );
        let empty = original.layered([erase.clone()])?;
        let mut blank = world();
        empty.load(&mut blank, "main")?;
        for name in ["pen", "pen.cap"] {
            assert!(blank.get::<Ink>(blank.find(name).unwrap()).is_none());
        }
        let draw =
            layer("draw", "scenes/main.add.toml", "entities.pen.ink.amount = 5\nentities.pen.parts.cap.ink.amount = 8");
        let redraw = original.layered([erase, draw])?;
        let mut picture = world();
        redraw.load(&mut picture, "main")?;
        for (name, amount) in [("pen", 5), ("pen.cap", 8)] {
            let ink = picture.get::<Ink>(picture.find(name).unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), (amount, 0));
        }
        let typo = original.layered([layer("bad", "scenes/main.add.toml", "entities.pen.remove = ['paint']")])?;
        assert!(typo.load(&mut world(), "main").is_err());
        Ok(())
    }

    #[test]
    fn a_patch_keeps_earlier_removals_in_an_entity_constant() -> Result<()> {
        let stock = Scenes::from_texts([
            ("prefabs/tip.toml", "ink.amount = 4\nparts.cap = {}"),
            ("values.toml", "drawing = { prefab = 'tip', remove = ['ink'] }"),
            ("scenes/main.toml", "entities.pen = '$drawing'"),
        ]);
        let scenes = stock.layered([layer("erase", "scenes/main.add.toml", "entities.pen.remove = ['parts.cap']")])?;
        let mut world = world();
        scenes.load(&mut world, "main")?;
        assert!(world.find("pen.cap").is_none());
        assert!(world.get::<Ink>(world.find("pen").unwrap()).is_none());
        Ok(())
    }

    #[test]
    fn removing_an_inherited_part_also_clears_its_local_table_entry() -> Result<()> {
        for parts in ["parts = '$caps'", "parts.cap.ink.amount = 2"] {
            let base = Scenes::from_texts([
                (VALUES, "caps.cap.ink.amount = 2".to_owned()),
                ("prefabs/tip.toml", "parts.cap.ink = { amount = 1, strength = 7 }".to_owned()),
                ("scenes/main.toml", format!("[entities.pen]\nprefab = 'tip'\n{parts}")),
            ]);
            let erase = layer("erase", "scenes/main.add.toml", "entities.pen.remove = 'parts.cap'");
            let draw = layer("draw", "scenes/main.add.toml", "entities.pen.parts.cap.ink.amount = 4");
            for edits in [vec![erase.clone()], vec![draw.clone(), erase.clone()]] {
                let mut current = world();
                base.layered(edits)?.load(&mut current, "main")?;
                assert!(current.find("pen.cap").is_none(), "{parts}");
            }
            let mut current = world();
            base.layered([erase, draw])?.load(&mut current, "main")?;
            let ink = current.get::<Ink>(current.find("pen.cap").unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), (4, 0));
        }
        Ok(())
    }

    #[test]
    fn removing_a_part_from_a_nested_constant_keeps_the_rest_and_rejects_unknown_names() -> Result<()> {
        let base = Scenes::from_texts([
            ("prefabs/tip.toml", "parts.nib.parts.cap.ink.amount = 1"),
            (
                "scenes/main.toml",
                "values.caps.cap.ink.amount = 2\nvalues.caps.clip.ink.amount = 3\n[entities.pen]\nprefab = 'tip'\nparts.nib.parts = '$caps'",
            ),
        ]);
        let erase = |part| {
            base.layered([layer("erase", "scenes/main.add.toml", &format!("entities.pen.remove = 'parts.nib.{part}'"))])
        };
        for part in ["parts.cap", "cap"] {
            let mut live = world();
            let scenes = erase(part)?;
            scenes.load(&mut live, "main")?;
            assert!(live.find("pen.nib.cap").is_none(), "{part}");
            assert_eq!(live.get::<Ink>(live.find("pen.nib.clip").unwrap()).unwrap().amount, 3);
        }
        assert!(erase("parts.typo")?.load(&mut world(), "main").is_err());
        Ok(())
    }

    #[test]
    fn recreating_a_member_of_a_table_constant_discards_its_old_fields() -> Result<()> {
        for (body, remove, field, name) in [
            ("entities = '$crew'", "remove = 'pen'", "entities.pen", "pen"),
            ("entities.art.parts = '$crew'", "entities.art.remove = 'parts.pen'", "entities.art.parts.pen", "art.pen"),
        ] {
            let stock = Scenes::from_texts([
                (VALUES, "crew.pen.ink = { amount = 4, strength = 7 }"),
                ("scenes/main.toml", body),
            ]);
            let scenes = stock.layered([
                layer("erase", "scenes/main.add.toml", remove),
                layer("draw", "scenes/main.add.toml", &format!("{field}.ink.amount = 5")),
            ])?;
            let mut world = world();
            scenes.load(&mut world, "main")?;
            let ink = world.get::<Ink>(world.find(name).unwrap()).unwrap();
            assert_eq!((ink.amount, ink.strength), (5, 0), "{body}");
        }
        Ok(())
    }

    #[test]
    fn reloading_a_stock_constant_charges_all_its_uses_before_publication() -> Result<()> {
        let fields = (0..40).map(|i| format!("entities.pen{i}.ink = '$big'")).collect::<Vec<_>>().join("\n");
        let base = Scenes::from_texts([("scenes/main.toml", fields), ("values.toml", "big = { amount = 1 }".into())]);
        let extra = layer("blue", "prefabs/tip.toml", "ink.amount = 2");
        let mut scenes = base.layered_bounded([extra], &mut (96 << 10))?;
        let original = scenes.hash();
        let value = format!("big = {{ amount = 4, words = '{}' }}", "x".repeat(4096));
        let faults = scenes.edited(&Edits::new().write(VALUES, value)).err().unwrap();
        assert!(faults.iter().any(|f| f.cause.contains("budget") && f.file == "scenes/main.toml"), "{faults:?}");
        assert_eq!(scenes.hash(), original);
        scenes.reload(&mut world(), &Edits::new().write(VALUES, "big = { amount = 3 }")).unwrap();
        let mut current = world();
        scenes.load(&mut current, "main")?;
        assert_eq!(current.get::<Ink>(current.find("pen39").unwrap()).unwrap().amount, 3);
        Ok(())
    }

    #[test]
    fn an_empty_table_forgets_earlier_writers_only_in_a_replacement() -> Result<()> {
        for (middle, conflicts) in [("data.add.toml", true), ("data.toml", false)] {
            let mut doc = Overlay::new("data.toml", Some(String::new()));
            doc.put("red", "data.add.toml", "ink.amount = 1")?;
            doc.put("empty", middle, "ink = {}")?;
            doc.put("gold", "data.add.toml", "ink.amount = 2")?;
            let (_, hints) = doc.finish();
            let both = hints.iter().any(|hint| hint.cause.contains("red") && hint.cause.contains("gold"));
            assert_eq!(both, conflicts, "{middle}: {hints:?}");
        }
        Ok(())
    }

    #[test]
    fn a_comment_keeps_the_patch_writer_and_collision_warning() -> Result<()> {
        let path = "scenes/main.toml";
        let mut scenes = stock().layered([
            layer("red", "scenes/main.add.toml", "entities.pen.ink.amount = 13"),
            layer("gold", "scenes/main.add.toml", "entities.pen.ink.amount = 16"),
        ])?;
        let mut current = world();
        scenes.load(&mut current, "main")?;
        let text = format!("# note\n{}", scenes.text(path).unwrap());
        let hash = scenes.hash();
        assert!(scenes.reload(&mut current, &Edits::new().write(path, text.clone())).unwrap().is_empty());
        let scenes = scenes.layered([])?;
        assert_eq!(scenes.text(path), Some(text.as_str()));
        assert_eq!(scenes.hash(), hash);
        let pen = scenes.where_from(&current, "pen/ink/amount")?;
        assert_eq!(pen.lines[0].0, "mods/gold/scenes/main.add.toml");
        assert!(scenes.check(current.types()).iter().any(|f| f.cause.contains("red") && f.cause.contains("gold")));
        Ok(())
    }

    #[test]
    fn tables_remove_nested_keys_and_lists_replace_whole() -> Result<()> {
        let mut doc = Overlay::new("data.json", Some(r#"{"a":{"b":1,"c":[1,2],"d":5}}"#.into()));
        doc.put("change", "data.add.json", r#"{"remove":["a.b"],"a":{"c":[9]}}"#)?;
        assert_eq!(doc.finish().0.unwrap(), r#"{"a":{"c":[9],"d":5}}"#);
        let mut doc = Overlay::new("data.toml", Some("a.b=1".into()));
        assert!(doc.put("change", "data.add.toml", "remove=['a.typo']").is_err());
        assert!(stock().layered([layer("new", "scenes/missing.add.toml", "")]).is_err());
        Ok(())
    }
}
