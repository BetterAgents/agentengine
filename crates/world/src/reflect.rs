//! A world as state: entities by name, and below them their components by name.
use crate::column::AnyColumn;
use crate::{Entity, Slot, Source, Types, World};
use agentengine_reflect::{Key, Kind, Map, Part, Reader, Reflect, Shape, Shapes, StateHash, Value, json};
use std::sync::Arc;

/// One entity, to look at.
struct View<'a> {
    world: &'a World,
    entity: Entity,
    columns: &'a [&'a dyn AnyColumn],
}

impl Reflect for View<'_> {
    fn part_kind(&self) -> Kind {
        Kind::Object
    }
    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        visit(Part { key: "id", item: &self.entity, saved: true });
        if let Some(parent) = self.world.parent(self.entity) {
            visit(Part { key: "parent", item: &self.world.label(parent), saved: true });
        }
        for column in self.columns {
            if let Some(item) = column.item(self.entity.index) {
                visit(Part { key: column.name(), item, saved: true });
            }
        }
    }
    fn set_at(&mut self, _: &[&str], _: &Value, reader: &mut Reader) {
        reader.problem("this is only a view", "");
    }
    fn from_value(_: &Value, reader: &mut Reader) -> Option<Self> {
        reader.problem("this is only a view", "");
        None
    }
    fn describe(_: &mut Shapes) -> Shape {
        Shape::Any
    }
}

impl World {
    /// The save without the live or reserved entities supplied by another source, such as a scene.
    /// Keep their handles and give them to [`restore_with`](Self::restore_with) when loading.
    pub fn save_except(&self, supplied: impl Fn(Entity) -> bool) -> Value {
        let columns = self.sorted();
        let entities: Vec<Value> = self
            .entities()
            .filter(|entity| !supplied(*entity))
            .map(|entity| {
                let mut one = Map::new();
                one.insert("id".into(), entity.to_value());
                if let Some(source) = self.source(entity) {
                    let (key, value) = match source {
                        Source::Stamp(stamp) => ("source_stamp", stamp.into()),
                        Source::Protected => ("source_protected", true.into()),
                    };
                    one.insert(key.into(), value);
                }
                if let Some(name) = self.name(entity) {
                    one.insert("name".into(), name.into());
                }
                if let Some(parent) = self.parent(entity) {
                    one.insert("parent".into(), parent.to_value());
                }
                let with = columns.iter().filter_map(|c| Some((c.name().to_owned(), c.item(entity.index)?.to_save())));
                one.insert("with".into(), Value::Object(with.collect()));
                Value::Object(one)
            })
            .collect();
        let free: Vec<Value> = self
            .free
            .iter()
            .map(|index| Entity { index: *index, generation: self.slots[*index as usize].generation }.to_value())
            .collect();
        let mut save = json!({"entities": entities, "free": free});
        if self.reserved != 0 {
            let reserved = self.slots.iter().enumerate().filter_map(|(index, slot)| {
                let entity = Entity { index: index as u32, generation: slot.generation };
                (!slot.alive && !self.free.contains(&entity.index) && !supplied(entity)).then(|| entity.to_save())
            });
            let reserved: Vec<_> = reserved.collect();
            if !reserved.is_empty() {
                save["reserved"] = Value::Array(reserved);
            }
        }
        save
    }

    /// Read [`save_except`](Self::save_except). Each supplied handle is live and empty (`true`)
    /// or reserved (`false`). An ordinary entity can already name one of them as its parent.
    pub fn restore_with(value: &Value, reader: &mut Reader, supplied: &[(Entity, bool)]) -> Option<Self> {
        let types = reader.context::<Types>().map(|types| (*types).clone()).unwrap_or_default();
        let mut world = Self::with_types(types);
        let Some(entities) = value.get("entities").and_then(Value::as_array) else {
            if !supplied.is_empty() {
                reader.problem("the saved entities are missing", "use a complete save");
                return None;
            }
            // Written by hand.
            world.set_at(&[], value, reader);
            return Some(world);
        };
        let free = value.get("free").and_then(Value::as_array).into_iter().flatten();
        let ids: Option<Vec<Entity>> = entities.iter().map(|e| Entity::from_value(&e["id"], reader)).collect();
        let free: Option<Vec<Entity>> = free.map(|e| Entity::from_value(e, reader)).collect();
        let (ids, free) = (ids?, free?);
        let reserved = value.get("reserved").and_then(Value::as_array).into_iter().flatten();
        let reserved: Vec<Entity> = reserved.map(|e| Entity::from_value(e, reader)).collect::<Option<_>>()?;
        world.reserved = reserved.len() + supplied.iter().filter(|(_, live)| !live).count();
        world.sparse = world.reserved > 0 || !supplied.is_empty();
        // Every place is accounted for. A damaged file cannot ask for a huge world.
        let mut slots = vec![None; ids.len() + free.len() + reserved.len() + supplied.len()];
        let others = free.iter().chain(&reserved).map(|e| (e, false));
        for (entity, alive) in ids.iter().map(|e| (e, true)).chain(others).chain(supplied.iter().map(|(e, a)| (e, *a)))
        {
            match slots.get_mut(entity.index as usize) {
                Some(slot @ None) => *slot = Some(Slot { generation: entity.generation, alive, ..Slot::default() }),
                _ => {
                    reader.problem(format!("the place of entity {entity} is wrong or taken"), "");
                    return None;
                }
            }
        }
        world.slots = slots.into_iter().flatten().collect();
        world.free = free.iter().map(|e| e.index).collect();
        for (entity, one) in ids.iter().zip(entities) {
            reader.within(&entity.to_string(), |reader| {
                if let Some(protected) = one.get("source_protected") {
                    if protected != true || one.get("source_stamp").is_some() {
                        reader.problem("invalid source protection", "use an intact save");
                        return;
                    }
                    world.protect_source(*entity);
                } else if let Some(stamp) = one.get("source_stamp") {
                    let Some(stamp) = stamp.as_u64() else {
                        reader.problem("invalid source stamp", "use an intact save");
                        return;
                    };
                    world.set_source_stamp(*entity, Some(stamp));
                }
                if let Some(name) = one["name"].as_str() {
                    world.rename(*entity, name);
                }
                if let Some(parent) = one.get("parent") {
                    let parent = Entity::from_value(parent, reader);
                    if let Err(fault) = world.attach(*entity, parent) {
                        reader.problem(fault.cause, fault.fix);
                    }
                }
                for (name, value) in one["with"].as_object().into_iter().flatten() {
                    world.set_component(*entity, name, &[], value, reader);
                }
            });
        }
        Some(world)
    }

    /// Change several components of one entity. `parent` attaches it.
    fn set_entity(&mut self, entity: Entity, value: &Value, reader: &mut Reader) {
        let Some(parts) = value.as_object() else {
            return reader.expected("components by name", value);
        };
        for (name, value) in parts {
            self.set_part(entity, name, &[], value, reader);
        }
    }

    fn change(&mut self, name: &str, path: &[&str], value: &Value, reader: &mut Reader) {
        let known = self.find(name).or_else(|| Entity::parse(name).filter(|e| self.contains(*e)));
        match (known, path.split_first()) {
            (Some(entity), None) if value.is_null() => {
                self.despawn(entity);
            }
            (Some(entity), None) => self.set_entity(entity, value, reader),
            (Some(entity), Some((part, path))) => self.set_part(entity, part, path, value, reader),
            (None, None) if value.is_object() && !name.starts_with('#') => {
                let entity = self.spawn(name);
                self.set_entity(entity, value, reader);
            }
            _ => {
                let names = self.names.0.keys().map(String::as_str);
                reader.problem("there is no such entity", agentengine_reflect::closest(name, names));
            }
        }
    }

    fn set_part(&mut self, entity: Entity, name: &str, path: &[&str], value: &Value, reader: &mut Reader) {
        match name {
            // It is part of what a query shows, and may come back with the rest.
            "id" => {
                if *value != entity.to_value() {
                    reader.within("id", |reader| reader.problem("the id of an entity cannot be changed", ""));
                }
            }
            "parent" => reader.within("parent", |reader| {
                let parent = match value.as_str() {
                    None if value.is_null() => None,
                    Some(name) => match self.find(name).or_else(|| Entity::parse(name)) {
                        Some(parent) => Some(parent),
                        None => return reader.problem(format!("there is no entity `{name}`"), ""),
                    },
                    None => return reader.expected("the name of an entity, or null", value),
                };
                if let Err(fault) = self.attach(entity, parent) {
                    reader.problem(fault.cause, fault.fix);
                }
            }),
            _ => reader.giving(self.names.clone(), |reader| {
                self.set_component(entity, name, path, value, reader);
            }),
        }
    }
}

impl Reflect for World {
    fn visit_mut(&mut self, visit: &mut dyn FnMut(&mut dyn std::any::Any)) {
        visit(self);
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn part_kind(&self) -> Kind {
        Kind::Object
    }

    fn to_save(&self) -> Value {
        self.save_except(|_| false)
    }

    fn hash_state(&self, hash: &mut StateHash) {
        hash.word(self.slots.len() as u64);
        for (index, slot) in self.slots.iter().enumerate() {
            let reserved = self.reserved != 0 && !slot.alive && !self.free.contains(&(index as u32));
            hash.word(u64::from(reserved) << 33 | u64::from(slot.generation) << 1 | u64::from(slot.alive));
            if slot.alive {
                hash.bytes(slot.name.as_deref().unwrap_or_default().as_bytes());
                hash.word(slot.parent.map_or(u64::MAX, Entity::to_bits));
            }
        }
        // Leave the fingerprint of a world without provenance unchanged.
        if let Some(sources) = self.sources.as_deref() {
            hash.bytes(b"source_stamps");
            hash.word(sources.len() as u64);
            for (entity, source) in sources {
                hash.word(entity.to_bits());
                match source {
                    Source::Stamp(stamp) => hash.word(*stamp),
                    Source::Protected => hash.bytes(b"protected"),
                }
            }
        }
        // A type without components counts as one that was never used.
        for column in self.sorted() {
            if !column.is_empty() {
                hash.bytes(column.name().as_bytes());
                column.hash(hash);
            }
        }
    }

    fn each_part(&self, visit: &mut dyn FnMut(Part<'_>)) {
        let columns = self.sorted();
        for entity in self.entities() {
            let view = View { world: self, entity, columns: &columns };
            visit(Part { key: &self.label(entity), item: &view, saved: true });
        }
    }

    fn with_part(&self, key: &str, visit: &mut dyn FnMut(&dyn Reflect)) -> bool {
        let entity = self.find(key).or_else(|| Entity::parse(key).filter(|e| self.contains(*e)));
        entity.map(|entity| visit(&View { world: self, entity, columns: &self.sorted() })).is_some()
    }

    /// `player/health/now` changes a component, `player/health` can add one, `player` can add an
    /// entity, and `null` removes what is there. After a problem the world is as before.
    fn set_at(&mut self, path: &[&str], value: &Value, reader: &mut Reader) {
        let before = (self.clone(), reader.problems().len());
        match path.split_first() {
            Some((name, rest)) => reader.within(name, |reader| self.change(name, rest, value, reader)),
            // A whole save, or some entities by name.
            None if value.get("entities").is_some_and(Value::is_array) => {
                let mut whole = Reader::tolerant().give(Arc::new(self.types.clone()));
                match Self::from_value(value, &mut whole) {
                    Some(new) if whole.problems().is_empty() => *self = new,
                    _ => whole.take_problems().into_iter().for_each(|p| reader.problem(p.cause, p.fix)),
                }
            }
            None => match value.as_object() {
                Some(entities) => {
                    for (name, value) in entities {
                        reader.within(name, |reader| self.change(name, &[], value, reader));
                    }
                }
                None => reader.expected("entities by name", value),
            },
        }
        if reader.problems().len() > before.1 {
            *self = before.0;
        }
    }

    /// Needs the `Types` of the game in the reader, see `Reader::give`.
    fn from_value(value: &Value, reader: &mut Reader) -> Option<Self> {
        Self::restore_with(value, reader, &[])
    }

    fn copy_state(&self, reader: &mut Reader) -> Option<Self> {
        let copy = |column: &Option<Box<dyn AnyColumn>>| match column {
            Some(column) => column.copy_state(reader).map(Some),
            None => Some(None),
        };
        Some(Self {
            columns: self.columns.iter().map(copy).collect::<Option<_>>()?,
            types: self.types.clone(),
            margin: self.margin.clone(),
            slots: self.slots.clone(),
            sources: self.sources.clone(),
            free: self.free.clone(),
            reserved: self.reserved,
            sparse: self.sparse,
            names: self.names.clone(),
            numbers: self.numbers.clone(),
            by_type: self.by_type.clone(),
        })
    }

    fn when_absent(_: bool) -> Option<Self> {
        Some(Self::new())
    }

    fn describe(_: &mut Shapes) -> Shape {
        Shape::Map(Box::new(Shape::Any))
    }
}

#[test]
fn source_stamps_follow_the_saved_instance_and_never_follow_a_reused_slot() {
    let mut world = World::new();
    let root = world.spawn("root");
    let child = world.spawn("child");
    world.attach(child, Some(root)).unwrap();
    let hash = |world: &World| {
        let mut hash = StateHash::new();
        world.hash_state(&mut hash);
        hash.finish()
    };
    let stock = world.clone();
    assert!(world.to_save()["entities"][0].get("source_stamp").is_none());
    assert!(world.sources.is_none());
    world.set_source_stamp(root, Some(u64::MAX));
    world.set_source_stamp(child, Some(6));
    // Recordings made before source protection used these fingerprints.
    assert_eq!(hash(&stock), 12_941_080_763_351_034_072);
    assert_eq!(hash(&world), 4_373_539_469_621_820_974);
    let mut reader = Reader::strict();
    for mut copy in [
        world.clone(),
        world.copy_state(&mut reader).unwrap(),
        World::from_value(&world.to_save(), &mut reader).unwrap(),
    ] {
        assert_eq!(hash(&copy), hash(&world));
        assert_eq!(copy.source_stamp(root), Some(u64::MAX));
        copy.despawn(root);
        let fresh = copy.spawn("root");
        assert_eq!(fresh.index(), root.index());
        assert_ne!(fresh, root);
        copy.set_source_stamp(root, Some(1));
        assert_eq!(copy.source_stamp(fresh), None);
        assert_eq!(copy.source_stamp(child), None);
        assert!(copy.sources.is_none());
    }
    world.set_source_stamp(child, None);
    world.set_source_stamp(root, None);
    assert!(world.sources.is_none());
    assert_eq!(world.to_save(), stock.to_save());
    assert_eq!(hash(&world), hash(&stock));
    world.set_source_stamp(root, Some(7));
    assert!(world.suspend(root) && world.resume(root));
    assert_eq!(world.source_stamp(root), None);
    assert!(reader.take_problems().is_empty());
}

#[test]
fn stock_and_stamped_worlds_keep_their_saved_bytes() {
    for (stamp, saved) in [
        (None, r#"{"entities":[{"id":"0v0","name":"pen","with":{}}],"free":[]}"#),
        (Some(0), r#"{"entities":[{"id":"0v0","source_stamp":0,"name":"pen","with":{}}],"free":[]}"#),
    ] {
        let (world, _) = agentengine_reflect::load::<World>(saved.as_bytes()).unwrap();
        assert_eq!(world.source_stamp(world.find("pen").unwrap()), stamp);
        assert!(world.protected_sources().next().is_none());
        assert_eq!(agentengine_reflect::save(&world), saved.as_bytes());
    }
}

#[test]
fn source_protection_follows_only_the_saved_instance() {
    let mut stock = World::new();
    let entity = stock.spawn("pen");
    let mut saved = stock.to_save();
    saved["entities"][0]["source_protected"] = true.into();
    let mut reader = Reader::strict();
    let kept = World::from_value(&saved, &mut reader).unwrap();
    assert_eq!(kept.to_save(), saved);
    assert_eq!(kept.source_stamp(entity), None);
    assert!(kept.protected_sources().eq([entity]));
    assert_ne!(agentengine_reflect::state_hash(&stock), agentengine_reflect::state_hash(&kept));
    for mut copy in [kept.clone(), kept.copy_state(&mut reader).unwrap()] {
        assert_eq!(copy.to_save(), saved);
        assert!(copy.suspend(entity) && copy.resume(entity));
        assert!(copy.sources.is_none());
    }
    let mut reused = kept.clone();
    assert!(reused.despawn(entity));
    let next = reused.spawn("pen");
    assert_eq!(entity.index(), next.index());
    reused.protect_source(entity);
    assert!(reused.sources.is_none());
    let mut cleared = kept;
    cleared.set_source_stamp(entity, None);
    assert_eq!(stock.to_save(), cleared.to_save());
    assert!(reader.take_problems().is_empty());
    let mut bad = saved.clone();
    bad["entities"][0]["source_stamp"] = 0.into();
    assert!(agentengine_reflect::parse::<World>(&bad).is_err());
    saved["entities"][0]["source_protected"] = 1.into();
    assert!(agentengine_reflect::parse::<World>(&saved).is_err());
}
