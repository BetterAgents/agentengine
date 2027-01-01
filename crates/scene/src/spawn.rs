//! From templates into a world, and out of it again.
use crate::build::{Builder, Piece, Template};
use crate::file::{Kind, Node, short};
use crate::layers::is_copy_of;
use crate::links::{Link, Target, replace_entities};
use crate::{Scenes, one};
use agentengine_core::{Fault, Result, Vec2, Vec3};
use agentengine_reflect::{Component, Cost, Reader, Reflect, Value, weigh};
use agentengine_world::{Entity, Transform, Transform2, Types, World};
use std::borrow::Cow;
use std::collections::BTreeSet;

/// Where an entity comes from. `load` and `spawn` give it to everything they make. With it a
/// changed file finds its entities again, also in a world that was saved.
#[derive(Clone, Debug, PartialEq, Reflect, Component)]
pub struct Origin {
    /// Such as `scenes/level.toml`. For what `spawn` made it is the file of the prefab.
    pub file: String,
    /// Its name in this file. Empty for the root of a prefab, and for the entity that stands
    /// for a whole scene.
    pub name: String,
    /// What it was made from.
    pub prefab: Option<String>,
    /// All entities of one `load` have the same here, which is the entity that stands for the
    /// scene. All of one `spawn` have the root.
    pub group: Entity,
}

/// What a scene has become.
#[derive(Clone, Debug)]
pub struct Loaded {
    /// The entity that stands for the scene. It is called `scene.level`, and has only an [`Origin`].
    pub scene: Entity,
    /// All others, in the order of the file.
    pub entities: Vec<Entity>,
    /// Names that the world had already, and what the new entities are called instead.
    pub renamed: Vec<(String, String)>,
}

/// What is different in one spawned entity: a place, or the same table as in a scene file.
///
/// `()` is nothing, a `Vec3` or `Vec2` the position, a `Transform` or `Transform2` the whole
/// transform, and a JSON value everything: `json!({"health": {"now": 5}, "parts": {"gun": {"damage": 2}}})`.
#[derive(Clone, Debug, Default)]
pub enum Changes {
    #[default]
    None,
    At(Vec3),
    At2(Vec2),
    Transform(Transform),
    Transform2(Transform2),
    Table(Value),
}

macro_rules! changes {
    ($($from:ty => $make:expr),+ $(,)?) => {$(
        impl From<$from> for Changes {
            fn from(value: $from) -> Self { $make(value) }
        }
    )+};
}
changes! {
    () => |()| Self::None,
    Vec3 => Self::At,
    Vec2 => Self::At2,
    Transform => Self::Transform,
    Transform2 => Self::Transform2,
    Value => Self::Table,
    &Value => |value: &Value| Self::Table(value.clone()),
}

/// How the new entities are called.
pub(crate) enum Names<'a> {
    /// As in the scene.
    Scene,
    /// The root of a prefab gets this name, and its parts begin with it. Empty for none.
    Root(&'a str),
}

impl Scenes {
    /// Add all entities of a scene to a world, in the order of the file. Other scenes stay, so a
    /// level can have a second one with its menu. See [`unload`].
    pub fn load(&self, world: &mut World, scene: &str) -> Result<Loaded> {
        let path = Kind::Scene.path(scene);
        let template = self.template(world.types(), &path)?;
        let lacks: Vec<Fault> = (template.needs.iter())
            .filter(|name| world.find(name).is_none())
            .map(|name| {
                Fault::new(format!("it needs an entity `{name}`, which the world does not have"))
                    .at(&path, 0)
                    .fix("spawn it, or load the scene that has it, before this one")
            })
            .collect();
        if !lacks.is_empty() {
            return Err(one(lacks));
        }
        let scene = world.spawn(&format!("scene.{scene}"));
        world.insert(scene, Origin { file: path.clone(), name: String::new(), prefab: None, group: scene });
        let entities = instantiate(world, &template, &path, Names::Scene, Some(scene))?;
        self.mark_instances(world, std::iter::once(scene).chain(entities.iter().copied()));
        let renamed = template.pieces.iter().zip(&entities).filter_map(|(piece, entity)| {
            let name = world.name(*entity).unwrap_or_default();
            (name != piece.name).then(|| (piece.name.clone(), name.to_owned()))
        });
        let renamed = renamed.collect();
        Ok(Loaded { scene, entities, renamed })
    }

    /// Whether a prefab stands in a flat world, by its own transform. `None` if it has no place, or if there is none of
    /// this name.
    pub fn is_flat(&self, types: &Types, prefab: &str) -> Option<bool> {
        self.template(types, &Kind::Prefab.path(prefab)).ok()?.pieces.first()?.is_flat()
    }

    /// How many entities [`spawn`](Self::spawn) makes of a prefab. `None` if there is none of this name, or if it has a
    /// mistake. Their components take from `left` what they [`weigh`].
    pub fn entities_of(&self, types: &Types, prefab: &str, left: &mut usize) -> Option<usize> {
        let template = self.template(types, &Kind::Prefab.path(prefab)).ok()?;
        for component in template.pieces.iter().flat_map(|piece| &piece.components) {
            if *left > 0 {
                weigh(component.item(), "", Cost::Copy, left);
            }
        }
        Some(template.pieces.len())
    }

    /// The names of the entities that the world has to have before [`spawn`](Self::spawn) can make this prefab.
    pub fn outside(&self, types: &Types, prefab: &str) -> Result<BTreeSet<String>> {
        let template = self.template(types, &Kind::Prefab.path(prefab))?;
        let mut names = BTreeSet::new();
        for piece in &template.pieces {
            let linked = piece.links.iter().flat_map(|link| &link.targets).map(|(_, target)| target);
            for target in linked.chain(piece.parent.as_ref().map(|(_, target)| target)) {
                if let Target::Outside(name) = target {
                    names.insert(name.clone());
                }
            }
        }
        Ok(names)
    }

    /// Whether a layer has written something of this prefab, or of what it uses.
    pub fn is_of_layers(&self, types: &Types, prefab: &str) -> bool {
        let own = self.own_template(types, &Kind::Prefab.path(prefab), false);
        self.stock(types).is_some() && !own.is_some_and(|own| self.is_unchanged(&own))
    }

    /// Add one prefab to a world. With an empty name it has none, which is best for bullets and
    /// the like. `changes` is a place, or the table that a scene file would have:
    /// see [`Changes`]. After a fault the world is as before.
    /// Changing fields of a layer's part leaves it under that layer's control.
    /// Removing it and adding a part of the same name makes a separate part that survives the layer.
    pub fn spawn(&self, world: &mut World, prefab: &str, name: &str, changes: impl Into<Changes>) -> Result<Entity> {
        let path = Kind::Prefab.path(prefab);
        let template = self.template(world.types(), &path)?;
        let mut inherited = template.pieces.len();
        let (changes, mut template, mut parent) = (changes.into(), Cow::Borrowed(&*template), None);
        if let Changes::Table(table) = &changes {
            let mut builder = Builder::new(self, world.types(), "", &[], false);
            builder.out.pieces = template.pieces.clone();
            builder.out.by_name = template.by_name.clone();
            inherited = builder.changes(&Node::from_value(table));
            if let Some(name) = table.get("parent") {
                parent = name.as_str().and_then(|name| world.find(name));
                if parent.is_none() {
                    builder.out.faults.push(Fault::new(format!("there is no entity {name} for `parent`")));
                }
            }
            if !builder.out.faults.is_empty() {
                let mut fault = one(builder.out.faults);
                fault.cause = format!("the changes of `{prefab}`: {}", fault.cause);
                return Err(fault);
            }
            template = Cow::Owned(builder.out);
        }
        let instances = instantiate(world, &template, &path, Names::Root(name), None)?;
        self.mark_instances(world, instances.iter().take(inherited).copied());
        let root = instances[0];
        if template.pieces[0].given && !matches!(changes, Changes::None | Changes::Table(_)) {
            // What is said here counts more, also if it is of the other kind.
            world.remove::<Transform>(root);
            world.remove::<Transform2>(root);
        }
        match changes {
            Changes::At(position) => match world.get_mut::<Transform>(root) {
                Some(transform) => transform.position = position,
                None => drop(world.insert(root, Transform::at(position))),
            },
            Changes::At2(position) => match world.get_mut::<Transform2>(root) {
                Some(transform) => transform.position = position,
                None => drop(world.insert(root, Transform2::at(position))),
            },
            Changes::Transform(transform) => drop(world.insert(root, transform)),
            Changes::Transform2(transform) => drop(world.insert(root, transform)),
            Changes::None | Changes::Table(_) => {}
        }
        world.attach(root, parent)?;
        Ok(root)
    }
}

/// Make the entities of a template. It finds everything that could be missing before it changes
/// the world.
pub(crate) fn instantiate(
    world: &mut World,
    template: &Template,
    file: &str,
    names: Names<'_>,
    group: Option<Entity>,
) -> Result<Vec<Entity>> {
    let outside = |target: &Target| match target {
        Target::Outside(name) if world.find(name).is_none() => {
            Err(Fault::new(format!("`{}` needs an entity `{name}`, which the world does not have", short(file)))
                .at(file, 0)
                .fix("spawn it, or load the scene that has it, before this one"))
        }
        _ => Ok(()),
    };
    for piece in &template.pieces {
        piece.parent.iter().try_for_each(|(_, target)| outside(target))?;
        piece.links.iter().flat_map(|link| &link.targets).try_for_each(|(_, target)| outside(target))?;
    }
    let mut entities = Vec::with_capacity(template.pieces.len());
    let mut root_name = String::new();
    for piece in &template.pieces {
        let entity = world.spawn_unnamed();
        let is_root = matches!(names, Names::Root(_)) && piece.name.is_empty();
        match names {
            Names::Scene => drop(world.rename(entity, &piece.name)),
            Names::Root("") => {}
            Names::Root(name) if piece.name.is_empty() => root_name = world.rename(entity, name),
            Names::Root(_) => drop(world.rename(entity, &format!("{root_name}.{}", piece.name))),
        }
        let group = group.or(entities.first().copied()).unwrap_or(entity);
        fill(world, entity, piece, file, group);
        if is_root {
            // The template of a prefab does not know what it is called from outside.
            world.get_mut::<Origin>(entity).into_iter().for_each(|o| o.prefab = Some(short(file).to_owned()));
        }
        entities.push(entity);
    }
    for (piece, entity) in template.pieces.iter().zip(&entities) {
        connect(world, *entity, piece, &|at| entities.get(at).copied())?;
    }
    Ok(entities)
}

/// Give a new entity its components.
pub(crate) fn fill(world: &mut World, entity: Entity, piece: &Piece, file: &str, group: Entity) {
    piece.components.iter().for_each(|component| world.put(entity, component));
    let (file, name, prefab) = (file.to_owned(), piece.name.clone(), piece.prefab.clone());
    world.insert(entity, Origin { file, name, prefab, group });
}

/// Attach it, and put real entities in place of names. All of them exist now.
pub(crate) fn connect(
    world: &mut World,
    entity: Entity,
    piece: &Piece,
    of: &dyn Fn(usize) -> Option<Entity>,
) -> Result<()> {
    let parent = match (&piece.parent, piece.around) {
        (Some((_, target)), _) => real(world, target, of),
        (None, around) => around.and_then(of),
    };
    if parent.is_some() {
        world.attach(entity, parent)?;
    }
    for link in &piece.links {
        let value = linked(world, link, &link.value, of);
        let path: Vec<&str> = link.path.iter().map(String::as_str).collect();
        let mut reader = Reader::strict().only_tell();
        world.set_component(entity, link.component, &path, &value, &mut reader);
        reader.finish()?;
    }
    Ok(())
}

fn real(world: &World, target: &Target, of: &dyn Fn(usize) -> Option<Entity>) -> Option<Entity> {
    match target {
        Target::Piece(at) => of(*at),
        Target::Outside(name) => world.find(name),
    }
}

/// Leads to nothing, the same in every run.
pub(crate) fn nobody() -> Entity {
    Entity::from_bits(u64::MAX)
}

/// A value of a template with real entities. For one that is gone it is [`nobody`].
pub(crate) fn linked(world: &World, link: &Link, value: &Value, of: &dyn Fn(usize) -> Option<Entity>) -> Value {
    replace_entities(value, &|handle| {
        let (_, target) = link.targets.iter().find(|(known, _)| *known == handle)?;
        Some(real(world, target, of).unwrap_or(nobody()).to_string())
    })
}

/// The scenes that are in a world, with the entity that stands for each.
pub fn loaded(world: &World) -> Vec<(String, Entity)> {
    let scenes = world.all::<Origin>().filter(|(_, origin)| origin.name.is_empty());
    scenes
        .filter(|(_, o)| Kind::of(&o.file) == Some(Kind::Scene))
        .map(|(e, o)| (short(&o.file).to_owned(), e))
        .collect()
}

/// Remove everything that [`Scenes::load`] made of this scene, with all that was attached to it.
/// Gives the number of scenes that were removed: 0 if it was not there.
pub fn unload(world: &mut World, scene: &str) -> usize {
    let scenes: Vec<Entity> = loaded(world).into_iter().filter(|(name, _)| name == scene).map(|(_, e)| e).collect();
    scenes.iter().filter(|scene| unload_one(world, **scene)).count()
}

/// The same for one of several, by [`Loaded::scene`]. `false` if it was gone.
pub fn unload_one(world: &mut World, scene: Entity) -> bool {
    let made = world.all::<Origin>().filter(|(_, origin)| origin.group == scene);
    let made: Vec<Entity> = made.map(|(entity, _)| entity).collect();
    for entity in made {
        world.despawn(entity);
    }
    !world.contains(scene)
}

/// Make an entity a part of a scene that is loaded, so that [`Scenes::to_text`] writes it and
/// `unload` removes it. What is attached to it comes along.
pub fn adopt(world: &mut World, entity: Entity, scene: &str) -> Result<()> {
    let Some((_, group)) = loaded(world).into_iter().find(|(name, _)| name == scene) else {
        return Err(Fault::new(format!("the scene `{scene}` is not loaded")).fix("load it first"));
    };
    if !world.contains(entity) {
        return Err(Fault::new("the entity is gone"));
    }
    let other = |world: &World, entity| {
        let origin = world.get::<Origin>(entity)?;
        (Kind::of(&origin.file) == Some(Kind::Scene)).then(|| short(&origin.file).to_owned())
    };
    if let Some(other) = other(world, entity) {
        if other == scene {
            return Ok(());
        }
        return Err(Fault::new(format!("`{}` belongs to the scene `{other}`", world.label(entity))));
    }
    let file = Kind::Scene.path(scene);
    let mut next = vec![entity];
    while let Some(entity) = next.pop() {
        next.extend(world.children(entity).iter().rev());
        if other(world, entity).is_some() {
            continue;
        }
        // What came from a prefab stays that, with its parts.
        let origin = world.get::<Origin>(entity).cloned();
        let made: Vec<(Entity, Origin)> = origin
            .iter()
            .flat_map(|old| {
                let same = world.all::<Origin>().filter(|(_, origin)| origin.group == old.group);
                same.map(|(entity, origin)| (entity, origin.clone())).collect::<Vec<_>>()
            })
            .collect();
        // Without its root a part is an entity like any other.
        let root = made.iter().find(|(_, origin)| origin.name.is_empty()).map(|(root, origin)| (*root, origin.clone()));
        let (root, prefab) = root.map_or((entity, None), |(root, origin)| (root, origin.prefab));
        let mut name = world.name(root).unwrap_or_default().replace('.', "-");
        if name.is_empty() {
            name = prefab.as_deref().unwrap_or("entity").replace(['.', '/'], "-");
        }
        // Where there is a `crate-1`, `crate` can be the table that makes them all.
        let taken = |name: &str| {
            let same = |other: &str| other == name || is_copy_of(other, name);
            world.all::<Origin>().any(|(_, o)| o.group == group && same(&o.name))
        };
        let mut unique = name.clone();
        let mut number = 2;
        while taken(&unique) {
            unique = format!("{name}-{number}");
            number += 1;
        }
        if world.name(root) != Some(unique.as_str()) {
            world.rename(root, &unique);
        }
        if root == entity && prefab.is_none() {
            world.set_source_stamp(entity, None);
            world.insert(entity, Origin { file: file.clone(), name: unique, prefab, group });
            continue;
        }
        for (entity, old) in made {
            let is_root = old.name.is_empty();
            let name = if is_root { unique.clone() } else { format!("{unique}.{}", old.name) };
            if !is_root {
                world.rename(entity, &name);
            }
            world.set_source_stamp(entity, None);
            world.insert(entity, Origin { file: file.clone(), name, prefab: old.prefab, group });
        }
    }
    Ok(())
}
