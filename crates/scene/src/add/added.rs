//! Which entities only a layer has brought. A save can go on without the layer, and a reload can tell a replacement by
//! the game from what the layer once made.
use crate::file::{Kind, VALUES};
use crate::{Change, Origin, Scenes};
use agentengine_reflect::{StateHash, Value};
use agentengine_world::{Entity, Types, World};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Binding the stamp to both handles prevents a new entity in the same slot or
/// a new adoption into another group from taking over a previous declaration.
fn stamp(entity: Entity, origin: &Origin) -> u64 {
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
pub(crate) fn protected(world: &mut World, old: &Scenes, new: &Scenes, changes: &mut Vec<Change>) -> BTreeSet<Entity> {
    let mut protected: BTreeSet<_> = world.protected_sources().collect();
    if old.sources.is_none() {
        return protected;
    }
    let mut remember = Vec::new();
    for (entity, origin) in world.all::<Origin>() {
        if !old.has_added(world.types(), origin) || world.source_stamp(entity) == Some(stamp(entity, origin)) {
            continue;
        }
        if protected.insert(entity) && !new.has_added(world.types(), origin) {
            remember.push(entity);
        }
    }
    for entity in remember {
        let name = world.label(entity);
        if let Some(stale) = world.source_stamp(entity) {
            changes.push(Change { path: format!("{name}/source_stamp"), before: stale.into(), after: Value::Null });
        }
        world.protect_source(entity);
        changes.push(Change { path: format!("{name}/source_protected"), before: Value::Null, after: true.into() });
    }
    protected
}

/// A surviving definition can move between the game and a layer without
/// changing a single field. A stamp is saved and hashed, so report it too.
pub(crate) fn transfer(world: &mut World, entity: Entity, old: &Scenes, new: &Scenes) -> Option<Change> {
    let origin = world.get::<Origin>(entity)?;
    let was = old.has_added(world.types(), origin);
    let now = new.has_added(world.types(), origin);
    if was == now {
        return None;
    }
    let before = world.source_stamp(entity);
    let after = now.then(|| stamp(entity, origin));
    world.set_source_stamp(entity, after);
    let path = format!("{}/source_stamp", world.label(entity));
    Some(Change { path, before: before.into(), after: after.into() })
}

impl Scenes {
    /// The names in a file that the game does not have by itself. A scene or a prefab that is new has the empty one too.
    /// `None` while one of both has mistakes, because nobody knows then.
    fn added(&self, types: &Types, path: &str) -> Option<Arc<BTreeSet<String>>> {
        self.sources.as_ref()?;
        if let Some(known) = self.cache_for(types).added.get(path) {
            return Some(known.clone());
        }
        let own = self.stock(types)?.template_in(types, path, &[]);
        let now = self.template_in(types, path, &[]).filter(|now| now.faults.is_empty())?;
        let mut names = BTreeSet::new();
        match &own {
            Some(own) if !own.faults.is_empty() => return None,
            Some(own) if Arc::ptr_eq(own, &now) => {}
            Some(own) => names.extend(now.names().filter(|name| own.find(name).is_none()).map(str::to_owned)),
            None => names.extend(now.names().chain([""]).map(str::to_owned)),
        }
        let names = Arc::new(names);
        self.cache_for(types).added.insert(path.to_owned(), names.clone());
        Some(names)
    }

    fn has_added(&self, types: &Types, origin: &Origin) -> bool {
        self.added(types, &origin.file).is_some_and(|names| names.contains(&origin.name))
    }

    /// A missing file may take away only an actual instance of its old definition.
    /// An absent stamp in an older save leaves the entity alone.
    pub fn missing_instance(&self, world: &World, entity: Entity, origin: &Origin) -> bool {
        let template = || self.template_in(world.types(), &origin.file, &[]);
        world.source_stamp(entity) == Some(stamp(entity, origin))
            && !template().is_some_and(|template| origin.name.is_empty() || template.find(&origin.name).is_some())
    }

    /// Stamp those of the new entities that only a layer has.
    pub(crate) fn mark_instances(&self, world: &mut World, entities: impl IntoIterator<Item = Entity>) {
        if self.sources.is_none() {
            return;
        }
        for entity in entities {
            if let Some(origin) = world.get::<Origin>(entity)
                && self.has_added(world.types(), origin)
            {
                let stamp = stamp(entity, origin);
                world.set_source_stamp(entity, Some(stamp));
            }
        }
    }

    /// The names that file layers have added to each scene and prefab, also in what it includes. The marker of a scene
    /// and the root of a prefab have the empty name. The files in the middle tell a save which layers it needs.
    pub fn additions(&self, types: &Types, mut visit: impl FnMut(&str, &[String], &BTreeSet<String>)) {
        for path in
            self.files.iter().filter(|(_, f)| matches!(f.kind, Kind::Scene | Kind::Prefab)).map(|(path, _)| path)
        {
            let Some(names) = self.added(types, path).filter(|names| !names.is_empty()) else { continue };
            let Some(template) = self.template_in(types, path, &[]) else { continue };
            let mut inputs: Vec<String> = template.uses.iter().cloned().collect();
            if inputs.iter().any(|path| self.files.get(path).is_some_and(|file| !file.used.is_empty())) {
                inputs.push(VALUES.into());
            }
            visit(path, &inputs, &names);
        }
    }
}
