//! What is supplied by files, and the much smaller part that belongs to the game.
use super::files::{Index, absolute};
use super::{Map, Origin};
use crate::build::value_at;
use crate::links::{Target, replace_entities};
use crate::reload::compare_with;
use agentengine_core::{Fault, Result, Vec3};
use agentengine_reflect::{Component, Reader, Reflect, Value, json};
use agentengine_world::{AnyComponent, Entity, Transform, Types, World};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Link {
    pub component: &'static str,
    pub path: Vec<String>,
    pub target: Entity,
}

/// The immutable, fully resolved entity before gameplay. Never contains a temporary handle from Later.
#[derive(Clone)]
pub(super) struct Original {
    pub name: String,
    pub parent: Option<Entity>,
    pub components: Vec<AnyComponent>,
    pub links: Vec<Link>,
    /// Ownership checks this every tick, even when no cell comes or goes.
    pub position: Option<Vec3>,
}

impl Index {
    pub fn original(&self, id: Entity) -> Result<Original> {
        let (source, at) = self.source(id);
        let piece = source.piece(at);
        let name = source.name(at);
        let mut components = piece.map_or_else(Vec::new, |p| p.components.clone());
        let origin = Origin {
            file: source.template.file.clone(),
            name: piece.map_or_else(String::new, |_| name.clone()),
            prefab: piece.and_then(|piece| piece.prefab.clone()),
            group: source.ids[0],
        };
        components.push(AnyComponent::new(origin));
        let mut links = Vec::new();
        for link in piece.into_iter().flat_map(|p| &p.links) {
            let Some(component) = components.iter_mut().find(|c| c.name() == link.component) else { continue };
            let resolve = |handle| {
                let (_, target) = link.targets.iter().find(|(known, _)| *known == handle)?;
                match target {
                    Target::Piece(at) => source.ids.get(at + 1).copied(),
                    Target::Outside(name) => self.names.get(absolute(name)).copied(),
                }
            };
            let value = replace_entities(&link.value, &|handle| resolve(handle).map(|id| id.to_string()));
            let path: Vec<_> = link.path.iter().map(String::as_str).collect();
            let mut reader = Reader::strict().only_tell();
            component.item_mut().set_at(&path, &value, &mut reader);
            reader.finish()?;
            if let [(handle, _)] = link.targets.as_slice()
                && link.value.is_string()
                && let Some(target) = resolve(*handle)
            {
                let mut test = Reader::strict().only_tell();
                component.clone().item_mut().set_at(&path, &Value::Null, &mut test);
                if test.problems().is_empty() {
                    links.push(Link { component: link.component, path: link.path.clone(), target });
                }
            }
        }
        let parent = piece.and_then(|piece| source.parent(piece, &self.names));
        Ok(Original::new(name, parent, components, links))
    }
}

impl Original {
    fn new(name: String, parent: Option<Entity>, components: Vec<AnyComponent>, links: Vec<Link>) -> Self {
        let position = components.iter().find_map(|c| c.get::<Transform>()).map(|t| t.position);
        Self { name, parent, components, links, position }
    }

    pub fn value(&self) -> Value {
        let components = self.components.iter().map(|c| (c.name().to_owned(), c.item().to_save()));
        json!({"name":self.name,"parent":self.parent.to_save(),"with":Value::Object(components.collect())})
    }

    pub fn place(&self, world: &mut World, id: Entity) {
        world.rename(id, &self.name);
        for component in &self.components {
            world.put(id, component);
        }
    }

    /// Rebuild changed components from a save. A null field is distinct from an absent key.
    pub fn changed(&self, types: &Types, patch: &Patch) -> Result<Self> {
        let mut value = self.value();
        patch.apply(&mut value)?;
        let Some(name) = value["name"].as_str() else { return Err(damaged()) };
        let mut reader = Reader::tolerant();
        let parent = Option::<Entity>::from_value(&value["parent"], &mut reader);
        let Some(with) = value["with"].as_object() else { return Err(damaged()) };
        let mut components = Vec::new();
        for (key, item) in with {
            let Some(component) = types.read(key, item, &mut reader) else {
                reader.finish()?;
                return Err(damaged());
            };
            components.push(component);
        }
        reader.finish()?;
        Ok(Self::new(name.to_owned(), parent.ok_or_else(damaged)?, components, Vec::new()))
    }
}

pub(super) fn damaged() -> Fault {
    Fault::new("the saved changes do not fit this map").fix("use the same map and its complete save")
}

#[derive(Clone, Debug, Default, Reflect)]
pub(super) struct Patch {
    pub edits: Vec<Edit>,
}

#[derive(Clone, Debug, Reflect)]
pub(super) struct Edit {
    pub path: Vec<String>,
    pub remove: bool,
    pub value: Value,
}

fn at_mut<'a>(value: &'a mut Value, path: &[String]) -> Option<&'a mut Value> {
    path.iter().try_fold(value, |value, step| match value {
        Value::Object(map) => map.get_mut(step),
        Value::Array(list) => list.get_mut(step.parse::<usize>().ok()?),
        _ => None,
    })
}

/// These two components occur on most entities. Equal float values alone would lose a change of sign at zero.
fn unchanged(world: &World, id: Entity, original: &AnyComponent) -> bool {
    if let Some(origin) = original.get::<Origin>() {
        return world.get::<Origin>(id) == Some(origin);
    }
    if let Some(transform) = original.get::<Transform>() {
        let bits = |Transform { position, rotation, scale }: &Transform| {
            (
                position.to_array().map(f32::to_bits),
                rotation.to_array().map(f32::to_bits),
                scale.to_array().map(f32::to_bits),
            )
        };
        return world.get::<Transform>(id).is_some_and(|now| bits(now) == bits(transform));
    }
    false
}

/// Avoid building a path for every unchanged field. Different key order falls through to compare_with.
fn same_save(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_save(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|((key, a), (other, b))| key == other && same_save(a, b))
        }
        _ => a == b && (!a.is_f64() || a.as_f64().map(f64::to_bits) == b.as_f64().map(f64::to_bits)),
    }
}

impl Patch {
    pub fn between(before: &Value, after: &Value) -> Self {
        let mut parts = Vec::new();
        compare_with(before, after, &mut Vec::new(), &mut parts, true);
        let edits = parts
            .into_iter()
            .map(|path| {
                let value = value_at(after, &path);
                Edit { path, remove: value.is_none(), value: value.cloned().unwrap_or(Value::Null) }
            })
            .collect();
        Self { edits }
    }

    /// A field changed in the file takes precedence. Other changes still belong to the game.
    pub fn rebase(&mut self, old: &Original, new: &Original) {
        let (old, new) = (old.value(), new.value());
        let mut parts = Vec::new();
        compare_with(&old, &new, &mut Vec::new(), &mut parts, true);
        self.edits.retain(|edit| !parts.iter().any(|part| part.starts_with(&edit.path) || edit.path.starts_with(part)));
    }

    fn apply(&self, value: &mut Value) -> Result<()> {
        for edit in &self.edits {
            let Some((key, steps)) = edit.path.split_last() else { return Err(damaged()) };
            let current = at_mut(value, steps).ok_or_else(damaged)?;
            match current {
                Value::Object(map) if edit.remove => {
                    map.remove(key);
                }
                Value::Object(map) => {
                    map.insert(key.clone(), edit.value.clone());
                }
                Value::Array(list) if !edit.remove => {
                    let at = key.parse::<usize>().map_err(|_| damaged())?;
                    *list.get_mut(at).ok_or_else(damaged)? = edit.value.clone();
                }
                _ => return Err(damaged()),
            }
        }
        Ok(())
    }
}

impl Map {
    /// The visible original at the instant of a save. A game can save after modifying the world
    /// but before the next step updates its links, so running bind on restore would be too soon.
    pub(super) fn visible<'a>(&self, id: Entity, original: &'a Original) -> Cow<'a, Original> {
        let mut visible = Cow::Borrowed(original);
        if self.state.waiting.contains_key(&id) {
            visible.to_mut().parent = None;
        }
        for &at in self.state.hidden.get(&id).into_iter().flatten() {
            let Some(link) = original.links.get(at) else { continue };
            let Some(component) = visible.to_mut().components.iter_mut().find(|c| c.name() == link.component) else {
                continue;
            };
            let path: Vec<_> = link.path.iter().map(String::as_str).collect();
            component.item_mut().set_at(&path, &Value::Null, &mut Reader::tolerant().only_tell());
        }
        visible
    }

    /// A suspended entity needs its intended links back, including those temporarily hidden.
    pub(super) fn difference(&self, id: Entity, original: &Original, suspending: bool) -> Patch {
        let mut parent = self.world.parent(id);
        if suspending && parent.is_none() {
            parent = self.state.waiting.get(&id).copied();
        }
        let current = |name: &str| {
            let mut now = self.world.component(id, name)?.to_save();
            if suspending {
                for &at in self.state.hidden.get(&id).into_iter().flatten() {
                    let Some(link) = original.links.get(at).filter(|link| link.component == name) else { continue };
                    if let Some(value @ Value::Null) = at_mut(&mut now, &link.path) {
                        *value = link.target.to_save();
                    }
                }
            }
            Some(now)
        };
        let name = self.world.name(id).unwrap_or_default();
        let names = self.world.component_names(id);
        let whole = || {
            let components = names.iter().filter_map(|&key| Some((key.to_owned(), current(key)?)));
            let now = json!({"name":name,"parent":parent.to_save(),"with":Value::Object(components.collect())});
            Patch::between(&original.value(), &now)
        };
        if name != original.name || parent != original.parent || names.len() != original.components.len() {
            return whole();
        }
        // The piece is in name order with Origin appended. Visit in world order, just as compare_with
        // visits matching keys. A replacement can change the whole `with` object, even at the same count.
        let mut file = original.components.iter();
        let origin = file.next_back();
        let mut patch = Patch::default();
        for &key in &names {
            let component = if key == Origin::NAME { origin } else { file.next() };
            let Some(component) = component.filter(|c| c.name() == key) else { return whole() };
            if unchanged(&self.world, id, component) {
                continue;
            }
            let Some(now) = current(key) else { return whole() };
            let before = component.item().to_save();
            if !same_save(&before, &now) {
                for mut edit in Patch::between(&before, &now).edits {
                    edit.path.splice(..0, ["with".to_owned(), key.to_owned()]);
                    patch.edits.push(edit);
                }
            }
        }
        patch
    }

    pub(super) fn insert(&mut self, id: Entity, original: Arc<Original>) -> Result<()> {
        self.place(id, original, false)
    }

    pub(super) fn place(&mut self, id: Entity, original: Arc<Original>, restoring: bool) -> Result<()> {
        let base = if restoring { self.visible(id, &original) } else { Cow::Borrowed(&*original) };
        let changed = self.away.get(&id).map(|patch| base.changed(self.world.types(), patch)).transpose()?;
        let item = changed.as_ref().unwrap_or(&base);
        if self.world.is_reserved(id) {
            self.world.resume(id);
        }
        item.place(&mut self.world, id);
        if let Some(parent) = item.parent {
            if restoring {
                self.world.attach(id, Some(parent))?;
            } else {
                self.state.waiting.insert(id, parent);
            }
        }
        if !original.links.is_empty() {
            self.linked.insert(id);
        }
        self.active.insert(id, original);
        self.away.remove(&id);
        Ok(())
    }

    /// A parent that leaves first is still the saved parent of its children,
    /// via `waiting`. Compute the whole batch against that same attachment
    /// tree, then detach and change the records in the promised order.
    pub(super) fn suspend_batch(&mut self, ids: &[Entity]) {
        if ids.len() < 32 {
            for &id in ids {
                self.suspend(id);
            }
            return;
        }
        let patches = agentengine_core::jobs::map(ids, |&id| {
            self.active.get(&id).map(|original| self.difference(id, original, true))
        });
        for (&id, patch) in ids.iter().zip(patches) {
            if let Some(patch) = patch {
                self.detach(id, patch);
            }
        }
    }

    pub(super) fn suspend(&mut self, id: Entity) {
        if let Some(original) = self.active.get(&id) {
            self.detach(id, self.difference(id, original, true));
        }
    }

    fn detach(&mut self, id: Entity, patch: Patch) {
        self.active.remove(&id);
        if !patch.edits.is_empty() {
            self.away.insert(id, Arc::new(patch));
        }
        for &child in self.world.children(id) {
            self.state.waiting.insert(child, id);
        }
        self.state.waiting.remove(&id);
        self.state.hidden.remove(&id);
        self.linked.remove(&id);
        self.world.suspend(id);
    }

    pub(super) fn bind(&mut self) -> Result<()> {
        let mut waiting = std::mem::take(&mut self.state.waiting);
        for (&child, &parent) in &waiting {
            if !self.world.contains(child) || self.world.parent(child).is_some() || !self.world.contains(parent) {
                continue;
            }
            // While the parent was away, the game may have put what is above it below this child.
            let mut above = Some(parent);
            while let Some(one) = above.filter(|one| *one != child) {
                above = self.world.parent(one);
            }
            if above.is_some() {
                let (child, parent) = (self.world.label(child), self.world.label(parent));
                self.warn(
                    Fault::new(format!(
                        "{parent} has come and is below {child} by now, so {child} is not put below it"
                    ))
                    .fix(format!("change the `parent` of one of them, or attach {child} to something else")),
                );
                continue;
            }
            self.world.attach(child, Some(parent))?;
        }
        waiting.retain(|&child, parent| {
            self.world.contains(child) && self.world.parent(child).is_none() && self.world.is_reserved(*parent)
        });
        self.state.waiting = waiting;
        for &id in &self.linked {
            let Some(original) = self.active.get(&id) else { continue };
            for (at, link) in original.links.iter().enumerate() {
                let hidden = self.state.hidden.get(&id).is_some_and(|links| links.contains(&at));
                let present = self.world.contains(link.target);
                if present && !hidden {
                    continue;
                }
                let now = self.world.component(id, link.component).map(|item| item.to_save());
                let value = now.as_ref().and_then(|v| value_at(v, &link.path));
                let visible = link.target.to_save();
                let next = if hidden && value.is_some_and(Value::is_null) {
                    if !present {
                        continue;
                    }
                    Some(visible)
                } else if !present && value == Some(&visible) {
                    Some(Value::Null)
                } else {
                    None
                };
                if let Some(value) = next {
                    let path: Vec<_> = link.path.iter().map(String::as_str).collect();
                    let mut reader = Reader::tolerant().only_tell();
                    self.world.set_component(id, link.component, &path, &value, &mut reader);
                    reader.finish()?;
                    if value.is_null() {
                        self.state.hidden.entry(id).or_default().insert(at);
                        continue;
                    }
                }
                if let Some(links) = self.state.hidden.get_mut(&id) {
                    links.remove(&at);
                    if links.is_empty() {
                        self.state.hidden.remove(&id);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(super) type Prepared = BTreeMap<Entity, Arc<Original>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cell, Scenes, Stays};
    use agentengine_core::Tick;
    use agentengine_reflect::save;

    #[test]
    fn a_departing_family_saves_the_same_edits_in_a_batch_or_one_at_a_time() -> Result<()> {
        let mut types = Types::new();
        crate::types(&mut types);
        let mut file = String::from("[entities.root]\n[entities.other]\n");
        for i in 0..48 {
            file.push_str(&format!("[entities.part{i}]\nparent = \"root\"\nat = [{i}, 0, 0]\n"));
        }
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", &file),
        ]);
        let mut map = scenes.map(&types, "test")?;
        map.hold(Cell::Grid(0, 0))?;
        map.step(Tick(0))?;
        let root = map.world.find("root").unwrap();
        let other = map.world.find("other").unwrap();
        let mut ids = vec![root];
        for i in 0..48 {
            let id = map.world.find(&format!("part{i}")).unwrap();
            if i % 2 == 0 {
                map.world.attach(id, Some(other))?;
            }
            if i % 3 == 0 {
                map.world.get_mut::<Transform>(id).unwrap().position.y = 2.;
            }
            ids.push(id);
        }
        ids.push(other);
        let mut serial = map.clone();
        for &id in &ids {
            serial.suspend(id);
        }
        map.suspend_batch(&ids);
        assert!(!map.away.is_empty());
        assert_eq!(save(&map), save(&serial));
        Ok(())
    }

    #[test]
    fn a_parent_that_comes_and_would_close_a_circle_is_left_out_and_told() -> Result<()> {
        let mut types = Types::new();
        crate::types(&mut types);
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\""),
            ("scenes/row/0_0.toml", "[entities.first]\n[entities.last]\nparent = \"middle\""),
            ("scenes/row/1_0.toml", "[entities.middle]\nparent = \"first\""),
        ]);
        let mut map = scenes.map(&types, "test")?;
        map.hold(Cell::Grid(0, 0))?;
        map.step(Tick(0))?;
        let [first, last] = ["first", "last"].map(|name| map.world.find(name).unwrap());
        map.world.attach(first, Some(last))?;
        let at = map.hold(Cell::Grid(1, 0))?;
        for tick in 1..=at.0 {
            map.step(Tick(tick))?;
        }
        let middle = map.world.find("middle").unwrap();
        let ends = [first, middle, last].into_iter().filter(|id| map.world.parent(*id).is_none());
        assert_eq!(ends.count(), 1);
        let told = map.take_warnings();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].cause.contains("is not put below it"), "{told:?}");
        // It is told once, and the map goes on.
        map.step(Tick(at.0 + 1))?;
        assert!(map.take_warnings().is_empty());
        Ok(())
    }

    #[test]
    fn departure_edits_match_the_whole_entity_byte_for_byte() -> Result<()> {
        #[derive(Clone, Component, Reflect)]
        struct Detail {
            target: Option<Entity>,
            samples: Vec<Vec<f32>>,
            notes: BTreeMap<String, Option<u32>>,
        }
        let mut types = Types::new();
        crate::types(&mut types);
        types.add::<Detail>();
        let scenes = Scenes::from_texts([
            ("maps/test.toml", "cell = 100\nnear = 0\nahead = 0\ncells = \"row/*\""),
            (
                "scenes/row/0_0.toml",
                r#"
                [entities.item]
                parent = "shelf"
                at = [3, 0, 1]
                detail = { target = "shelf", samples = [[0, 1]], notes = { first = 1 } }
                [entities.box]
            "#,
            ),
            ("scenes/row/1_0.toml", "[entities.shelf]"),
        ]);
        let mut map = scenes.map(&types, "test")?;
        let cell = Cell::Grid(0, 0);
        map.hold(cell.clone())?;
        map.step(Tick(0))?;
        let item = map.world.find("item").unwrap();
        let holder = map.world.find("box").unwrap();
        let original = map.active[&item].clone();
        assert!(map.world.parent(item).is_none());
        assert!(map.world.get::<Detail>(item).unwrap().target.is_none());
        assert!(map.difference(item, &original, true).edits.is_empty());

        map.world.get_mut::<Detail>(item).unwrap().samples[0][0] = -0.;
        map.world.get_mut::<Transform>(item).unwrap().position.y = -0.;
        assert_eq!(map.difference(item, &original, true).edits.len(), 2);
        map.world.get_mut::<Detail>(item).unwrap().notes.insert("second".into(), None);
        map.world.get_mut::<Origin>(item).unwrap().name = "label".into();
        let transform = map.world.get_mut::<Transform>(item).unwrap();
        transform.rotation.x = -0.;
        transform.scale.z = 2.;
        // A departure puts the temporarily hidden target and parent back before comparison.
        let mut after = original.value();
        after["with"]["detail"]["samples"][0][0] = json!(-0.0);
        after["with"]["detail"]["notes"]["second"] = Value::Null;
        after["with"]["origin"]["name"] = json!("label");
        after["with"]["transform"] = transform.to_save();
        // The current components are visited in name order, including origin.
        after["with"].as_object_mut().unwrap().sort_keys();
        let expected = Patch::between(&original.value(), &after);
        assert_eq!(save(&map.difference(item, &original, true)), save(&expected));

        map.world.rename(item, "parcel");
        map.world.attach(item, Some(holder))?;
        map.world.get_mut::<Detail>(item).unwrap().target = Some(holder);
        after["name"] = json!("parcel");
        after["parent"] = holder.to_save();
        after["with"]["detail"]["target"] = holder.to_save();
        // Replacing the only component is an edit of the whole object.
        map.world.remove::<Origin>(holder);
        map.world.insert(holder, Stays(false));
        map.release(&cell)?;
        map.step(Tick(1))?;
        assert_eq!(save(&*map.away[&item]), save(&Patch::between(&original.value(), &after)));
        assert_eq!(map.away[&holder].edits[0].path, ["with"]);
        Ok(())
    }
}
