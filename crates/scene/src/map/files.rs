//! Read a map and check names across all scenes before the first arrival.
use super::{Budget, Cell, Job, schedule::Run};
use crate::build::{Builder, Piece, Template, join_path};
use crate::file::{File, Kind, short};
use crate::links::Target;
use crate::{Scenes, layers};
use agentengine_core::{Fault, Result, Transform3D, Vec3};
use agentengine_reflect::{Key, Reader, Reflect, StateHash, Value, closest};
use agentengine_world::{Entity, Types};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, Weak};

#[derive(Reflect)]
pub(super) struct Settings {
    pub cell: f64,
    pub near: f64,
    pub ahead: u32,
    pub cells: String,
    pub always: Vec<String>,
    pub places: BTreeMap<String, Place>,
    #[reflect(default = Budget::default())]
    pub budget: Budget,
}

#[derive(Reflect)]
pub(super) struct Place {
    scene: String,
    pub doors: Vec<String>,
}

impl Settings {
    fn read(scenes: &Scenes, file: &File) -> Result<Self, Vec<Fault>> {
        let mut reader = Reader::strict();
        let mut value = file.root.value();
        if let Some(table) = value.as_object_mut() {
            table.remove("values");
        }
        let settings = Self::from_value(&value, &mut reader);
        let mut faults: Vec<_> = reader
            .take_problems()
            .into_iter()
            .map(|problem| {
                let at = file.root.locate(&problem.path, problem.key.as_deref());
                let cause = if problem.path.is_empty() {
                    problem.cause
                } else {
                    format!("{}: {}", problem.path, problem.cause)
                };
                scenes.fault(file, at, cause, problem.fix)
            })
            .collect();
        let Some(settings) = settings else { return Err(faults) };
        if !settings.cell.is_finite() || settings.cell <= 0. {
            faults.push(scenes.fault(
                file,
                file.root.below("cell").at,
                "cell is not a positive distance",
                "give its side in metres",
            ));
        }
        if !settings.near.is_finite() || settings.near < 0. {
            faults.push(scenes.fault(
                file,
                file.root.below("near").at,
                "near is not a finite, nonnegative distance",
                "give a distance in metres",
            ));
        }
        if !settings.budget.valid() {
            faults.push(scenes.fault(
                file,
                file.root.below("budget").at,
                "a tick has no room for work",
                "allow at least one entity, collider and tile per tick",
            ));
        }
        if faults.is_empty() { Ok(settings) } else { Err(faults) }
    }

    fn entries(&self, scenes: &Scenes, file: &File) -> Result<BTreeMap<Cell, String>, Vec<Fault>> {
        let mut entries = BTreeMap::new();
        let mut faults = Vec::new();
        let at = file.root.below("cells").at;
        let found = layers::included(scenes, file, &self.cells);
        if found.is_empty() {
            faults.push(scenes.fault(
                file,
                at,
                format!("no cells match `{}`", self.cells),
                "write a scene such as scenes/grid/0_0.toml and set cells = \"grid/*\"",
            ));
        }
        for name in found {
            let Some(cell @ Cell::Grid(x, z)) = Cell::grid(name.rsplit('/').next().unwrap_or(name)) else {
                faults.push(scenes.fault(
                    file,
                    at,
                    format!("`{name}` has no cell coordinates"),
                    "name the scene X_Z.toml, such as 3_-2.toml",
                ));
                continue;
            };
            if [x, z].iter().any(|n| f64::from(*n) * self.cell < -8000. || (f64::from(*n) + 1.) * self.cell > 8000.) {
                faults.push(scenes.fault(
                    file,
                    at,
                    format!("cell {cell} extends past 8 km from the origin"),
                    "move it closer or use a smaller cell size",
                ));
            }
            if let Some(other) = entries.insert(cell, name.to_owned()) {
                faults.push(scenes.fault(
                    file,
                    at,
                    format!("cells `{other}` and `{name}` overlap"),
                    "give each scene different X_Z coordinates",
                ));
            }
        }
        for name in &self.always {
            if entries.insert(Cell::Always(name.clone()), name.clone()).is_some() {
                faults.push(scenes.fault(
                    file,
                    file.root.below("always").at,
                    format!("`{name}` is in always twice"),
                    "name each scene only once",
                ));
            }
        }
        for (name, place) in &self.places {
            let path = format!("places/{name}");
            if name.is_empty() || name.contains(['/', '*']) {
                faults.push(scenes.fault(
                    file,
                    file.root.below(&path).key,
                    "a place needs a name",
                    "write a name without / or *",
                ));
            }
            if place.doors.is_empty() {
                faults.push(scenes.fault(
                    file,
                    file.root.below(&path).key,
                    format!("place `{name}` has no doors"),
                    "give doors a list of entity names",
                ));
            }
            entries.insert(Cell::Place(name.clone()), place.scene.clone());
        }
        if faults.is_empty() { Ok(entries) } else { Err(faults) }
    }
}

/// One scene, including the prefabs and other scenes needed to prepare it.
pub(super) struct Source {
    pub template: Arc<Template>,
    pub hash: u64,
    pub colliders: u32,
    /// One flag per handle, including the scene marker. Reused for both directions.
    pub solid: Box<[bool]>,
    /// First the scene itself, then the entities in template order.
    pub ids: Vec<Entity>,
    pub job: Mutex<Weak<Job>>,
}

impl Source {
    pub fn collider(piece: &Piece) -> bool {
        ["solid", "collider", "terrain", "scatter"].iter().any(|name| piece.get(name).is_some())
    }
    pub fn marker(&self) -> String {
        format!("scene.{}", short(&self.template.file).replace('/', "_"))
    }
    pub fn piece(&self, at: usize) -> Option<&Piece> {
        at.checked_sub(1).and_then(|i| self.template.pieces.get(i))
    }
    pub fn name(&self, at: usize) -> String {
        self.piece(at).map_or_else(|| self.marker(), |piece| piece.name.clone())
    }
    pub fn parent(&self, piece: &Piece, names: &BTreeMap<String, Entity>) -> Option<Entity> {
        match &piece.parent {
            Some((_, Target::Outside(name))) => names.get(absolute(name)).copied(),
            _ => piece.above().map(|i| self.ids[i + 1]),
        }
    }
}

pub(super) fn absolute(name: &str) -> &str {
    name.strip_prefix('/').unwrap_or(name)
}

/// Shared by copies. A file edit makes another index and keeps the handles of the names it knows.
pub(super) struct Index {
    pub name: String,
    pub hash: u64,
    pub settings: Settings,
    pub sources: BTreeMap<Cell, Source>,
    pub names: BTreeMap<String, Entity>,
    pub by_id: BTreeMap<Entity, (Cell, usize)>,
    pub doors: BTreeMap<Entity, Vec3>,
    /// Empty unless a reload has changed the order of handles.
    pub layout: Vec<Run>,
}

impl Scenes {
    /// Determine where a reference outside the scene is allowed. Leave errors to check_maps.
    pub(crate) fn map_members(&self) -> BTreeSet<String> {
        let mut members = BTreeSet::new();
        for file in self.files.values().filter(|file| file.kind == Kind::Map) {
            if let Ok(settings) = Settings::read(self, file) {
                let cells = layers::included(self, file, &settings.cells);
                let places = settings.places.values().map(|p| p.scene.as_str());
                for name in cells.into_iter().chain(places).chain(settings.always.iter().map(String::as_str)) {
                    members.insert(Kind::Scene.path(name));
                }
            }
        }
        members
    }

    pub(crate) fn check_maps(&self, types: &Types) -> Vec<Fault> {
        self.maps().flat_map(|name| Index::read(self, types, name).err().unwrap_or_default()).collect()
    }
}

impl Index {
    pub fn read(scenes: &Scenes, types: &Types, name: &str) -> Result<Self, Vec<Fault>> {
        let Some(file) = scenes.files.get(&Kind::Map.path(name)) else {
            let fix = closest(name, scenes.maps());
            let fix = if fix.is_empty() { format!("write maps/{name}.toml") } else { fix };
            return Err(vec![Fault::new(format!("there is no map `{name}`")).fix(fix)]);
        };
        if !file.faults.is_empty() {
            return Err(scenes.mistakes(file));
        }
        let mut expected = Types::new();
        super::types(&mut expected);
        for name in expected.names() {
            if types.contains(name) && !types.agree(&expected, name) {
                return Err(vec![scenes.fault(
                    file,
                    0,
                    format!("the map component `{name}` has the name of another component"),
                    "give the other component a different name with `#[component(name = \"...\")]`",
                )]);
            }
        }
        let settings = Settings::read(scenes, file)?;
        let entries = settings.entries(scenes, file)?;
        let mut faults = Vec::new();
        let mut sources = BTreeMap::new();
        let mut files = BTreeSet::new();
        let mut hash = StateHash::new();
        file.root.hash(&mut hash);
        for (cell, scene) in entries {
            let path = Kind::Scene.path(&scene);
            let key = match &cell {
                Cell::Always(_) => "always".into(),
                Cell::Grid(..) => "cells".into(),
                Cell::Place(name) => format!("places/{name}/scene"),
            };
            let at = file.root.below(&key).at;
            if !files.insert(path.clone()) {
                faults.push(scenes.fault(
                    file,
                    at,
                    format!("scene `{scene}` belongs to two cells"),
                    "list each scene only once",
                ));
                continue;
            }
            if !scenes.files.contains_key(&path) {
                let fix = closest(&scene, scenes.scenes());
                let fix = if fix.is_empty() { format!("write {path}") } else { fix };
                faults.push(scenes.fault(file, at, format!("there is no scene `{scene}`"), fix));
                continue;
            }
            let template = match scenes.template(types, &path) {
                Ok(template) => template,
                Err(fault) => {
                    faults.push(fault);
                    continue;
                }
            };
            let mut input = StateHash::new();
            for used in &template.uses {
                input.bytes(used.as_bytes());
                if let Some(file) = scenes.files.get(used) {
                    scenes.hash_file(file, &mut input);
                }
            }
            let input = input.finish();
            hash.bytes(cell.text().as_bytes());
            hash.word(input);
            let solid: Box<[_]> = std::iter::once(false).chain(template.pieces.iter().map(Source::collider)).collect();
            let colliders = solid.iter().filter(|&&s| s).count() as u32;
            sources.insert(
                cell,
                Source { template, hash: input, colliders, solid, ids: Vec::new(), job: Mutex::default() },
            );
        }
        let mut index = Self {
            name: name.to_owned(),
            hash: hash.finish(),
            settings,
            sources,
            names: BTreeMap::new(),
            by_id: BTreeMap::new(),
            doors: BTreeMap::new(),
            layout: Vec::new(),
        };
        let mut next = 0..=u32::MAX;
        faults.extend(
            index
                .assign(|_| next.next().map(|slot| Entity::from_bits(u64::from(slot))))
                .map_err(|fault| vec![fault])?
                .into_iter()
                .map(|fault| scenes.blame(fault)),
        );
        index.check(scenes, types, file, &mut faults);
        if !faults.is_empty() {
            return Err(faults);
        }
        index.locate_doors();
        Ok(index)
    }

    pub fn assign(&mut self, mut id: impl FnMut(&str) -> Option<Entity>) -> Result<Vec<Fault>> {
        let mut duplicates = Vec::new();
        self.names.clear();
        self.by_id.clear();
        for (cell, source) in &mut self.sources {
            source.ids.clear();
            for at in 0..=source.template.pieces.len() {
                let name = source.name(at);
                let entity = id(&name).ok_or_else(|| {
                    Fault::new("the map has more names than handles").fix("check the map size and use a complete save")
                })?;
                if let Some(first) = self.names.get(&name) {
                    let other = &self.by_id[first].0;
                    duplicates.push(
                        Fault::new(format!("two cells, {other} and {cell}, have an entity `{name}`"))
                            .at(&source.template.file, 0)
                            .fix("give every entity of this map its own name"),
                    );
                }
                self.names.insert(name, entity);
                self.by_id.insert(entity, (cell.clone(), at));
                source.ids.push(entity);
            }
        }
        self.layout = Run::of(self.sources.values().flat_map(|source| source.ids.iter().copied()));
        if matches!(self.layout.as_slice(), [run] if run.first.to_bits() == 0) {
            self.layout.clear();
        }
        Ok(duplicates)
    }

    pub fn source(&self, entity: Entity) -> (&Source, usize) {
        let (cell, at) = &self.by_id[&entity];
        (&self.sources[cell], *at)
    }

    /// Reuse the answer for a run of handles from the same file. An empty layout means
    /// assign produced one consecutive run starting at 0v0. Compare both parts of the
    /// handle so a game spawn reusing a despawned slot cannot fall inside the run.
    pub fn by_home<'a, T: Copy>(&'a self, query: impl Fn(&'a Cell) -> T) -> impl FnMut(Entity) -> Option<T> {
        let mut last = None;
        move |id| {
            if let Some((first, end, value)) = last
                && (first..=end).contains(&id.to_bits())
            {
                return Some(value);
            }
            let (home, _) = self.by_id.get(&id)?;
            let value = query(home);
            if self.layout.is_empty() {
                let ids = &self.sources[home].ids;
                last = Some((ids.first()?.to_bits(), ids.last()?.to_bits(), value));
            }
            Some(value)
        }
    }

    fn check(&self, scenes: &Scenes, types: &Types, file: &File, faults: &mut Vec<Fault>) {
        let advice = |name: &str| {
            let close = closest(name, self.names.keys().map(String::as_str));
            if close.is_empty() { "give an entity of this map".to_owned() } else { close }
        };
        for (name, place) in &self.settings.places {
            for (i, door) in place.doors.iter().enumerate() {
                if !self.names.contains_key(door) {
                    let at = file.root.below(&format!("places/{name}/doors/{i}")).at;
                    faults.push(scenes.fault(
                        file,
                        at,
                        format!("door `{door}` of `{name}` has no entity"),
                        advice(door),
                    ));
                }
            }
        }
        for source in self.sources.values() {
            let template = &source.template;
            let own = &scenes.files[&template.file];
            for name in &template.needs {
                if !self.names.contains_key(absolute(name)) {
                    let refers = |target: &Target| matches!(target, Target::Outside(other) if other == name);
                    let at = template.pieces.iter().find_map(|piece| {
                        if piece.parent.as_ref().is_some_and(|(_, target)| refers(target)) {
                            return Some((&piece.name, "parent".to_owned()));
                        }
                        let link =
                            piece.links.iter().find(|link| link.targets.iter().any(|(_, target)| refers(target)))?;
                        Some((&piece.name, join_path(&[link.component, &link.path.join("/")])))
                    });
                    if let Some((entity, path)) = at {
                        let mut builder = Builder::new(scenes, types, &template.file, &[], false);
                        builder.unknown_entity(own, entity, &path, name);
                        faults.extend(builder.out.faults.into_iter().map(|fault| fault.fix(advice(absolute(name)))));
                        continue;
                    }
                    faults.push(scenes.fault(
                        own,
                        own.root.below("needs").at,
                        format!("no cell has an entity `{name}`"),
                        advice(absolute(name)),
                    ));
                }
            }
            for piece in &template.pieces {
                for link in &piece.links {
                    if !link.targets.iter().any(|(_, target)| matches!(target, Target::Outside(_))) {
                        continue;
                    }
                    let Some(mut component) = piece.get(link.component).cloned() else { continue };
                    let mut reader = Reader::strict().only_tell();
                    let path: Vec<_> = link.path.iter().map(String::as_str).collect();
                    component.item_mut().set_at(&path, &Value::Null, &mut reader);
                    if !reader.problems().is_empty() || link.value.as_str().is_none() {
                        let at = own
                            .root
                            .get("entities")
                            .and_then(|table| table.get(&piece.name))
                            .map_or(0, |node| node.key);
                        faults.push(scenes.fault(
                            own,
                            at,
                            format!("{}.{} links to another cell and cannot be empty", piece.name, link.component),
                            "use Option<Entity> for a link that can be away",
                        ));
                    }
                }
            }
        }
        // A parent inside one scene has already been checked by the scene builder.
        let mut checked = BTreeSet::new();
        for &id in self.by_id.keys() {
            let mut next = Some(id);
            let mut path = BTreeSet::new();
            while let Some(entity) = next.filter(|e| !checked.contains(e)) {
                if !path.insert(entity) {
                    let (source, at) = self.source(entity);
                    faults.push(scenes.fault(
                        file,
                        0,
                        format!("the parents of `{}` lead back to it", source.name(at)),
                        "remove one parent",
                    ));
                    break;
                }
                let (source, at) = self.source(entity);
                next = source.piece(at).and_then(|piece| source.parent(piece, &self.names));
            }
            checked.extend(path);
        }
    }

    pub fn locate_doors(&mut self) {
        self.doors.clear();
        for name in self.settings.places.values().flat_map(|p| &p.doors) {
            let door = self.names[name];
            let mut pose = Transform3D::IDENTITY;
            let mut next = Some(door);
            while let Some(entity) = next {
                let (source, at) = self.source(entity);
                let Some(piece) = source.piece(at) else { break };
                if let Some(transform) = piece.transform() {
                    pose = transform.matrix() * pose;
                }
                next = source.parent(piece, &self.names);
            }
            self.doors.insert(door, pose.origin);
        }
    }
}
