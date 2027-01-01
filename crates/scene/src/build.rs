//! From files to templates: every entity with its components ready, and every mistake with its place.
use crate::file::{Data, File, Kind, Node, short};
use crate::layers::{DEEPEST, copy_number, included, is_copy_of, layers, makes_copies, means_all};
use crate::links::{Link, Target, find_links, resolve};
use crate::place::{self, Place, Places};
use crate::{Origin, Scenes};
use agentengine_core::{Fault, Quat, Transform3D, Vec2, Vec3};
use agentengine_reflect::{Component, Reader, Value, closest};
use agentengine_world::{AnyComponent, Mistake, Transform, Transform2, Types};
use indexmap::IndexMap;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// Words in the table of an entity that are no components.
pub(crate) const WORDS: [&str; 5] = ["prefab", "parent", "at", "remove", "parts"];
/// The same at the top of a prefab file.
pub(crate) const PREFAB_WORDS: [&str; 6] = ["extends", "values", "needs", "spawned", "remove", "parts"];
pub(crate) const SCENE_WORDS: [&str; 6] = ["include", "values", "needs", "floor", "remove", "entities"];

/// Without `floor` in the scene, an entity below this height was probably put there by mistake.
const FLOOR: f64 = -100.;

/// Two of a prefab that has two of another, and so on, are soon more than the memory can hold.
const MOST: usize = 250_000;

/// What layers can add to the entities of one file.
const MORE: usize = 100_000;

/// More mistakes than this in one file of a layer are not worth looking for the closest names.
pub(crate) const FAULTS: usize = 64;

/// An entity to be.
#[derive(Clone, Default)]
pub(crate) struct Piece {
    /// `player` or `player.gun`. The root of a prefab has none.
    pub name: String,
    /// The piece around it.
    pub around: Option<usize>,
    /// What `parent` says, and what that is.
    pub parent: Option<(String, Target)>,
    pub prefab: Option<String>,
    /// By name.
    pub components: Vec<AnyComponent>,
    pub links: Vec<Link>,
    /// The component of the entity around it that has asked for it.
    pub made: Option<&'static str>,
    /// It is one of a list in `at`.
    listed: bool,
    /// Components with a mistake, so that later changes of them are not blamed for it.
    broken: Vec<String>,
    /// Somebody has taken its place away, so it gets none by itself.
    placeless: bool,
    /// Its place is the one that it got because no file says any, see [`Builder::give_places`].
    pub given: bool,
    gone: bool,
}

impl Piece {
    pub fn get(&self, name: &str) -> Option<&AnyComponent> {
        let at = self.components.binary_search_by(|c| c.name().cmp(name)).ok()?;
        Some(&self.components[at])
    }
    fn get_mut(&mut self, name: &str) -> Option<&mut AnyComponent> {
        let at = self.components.binary_search_by(|c| c.name().cmp(name)).ok()?;
        Some(&mut self.components[at])
    }
    pub fn set(&mut self, component: AnyComponent) {
        match self.components.binary_search_by(|c| c.name().cmp(component.name())) {
            Ok(at) => self.components[at] = component,
            Err(at) => self.components.insert(at, component),
        }
    }
    fn remove(&mut self, name: &str) -> bool {
        self.placeless |= [Transform::NAME, Transform2::NAME].contains(&name);
        self.links.retain(|link| link.component != name);
        let count = self.components.len();
        self.components.retain(|c| c.name() != name);
        self.components.len() < count
    }
    /// What it is attached to, as far as this template knows.
    pub fn above(&self) -> Option<usize> {
        match &self.parent {
            Some((_, Target::Piece(at))) => Some(*at),
            _ => self.around,
        }
    }
    pub fn transform(&self) -> Option<&Transform> {
        self.get(Transform::NAME)?.get()
    }
    pub fn transform2(&self) -> Option<&Transform2> {
        self.get(Transform2::NAME)?.get()
    }
    /// Forget a place that no file has said, so that whoever makes more of this can still decide.
    fn take_back(&mut self) {
        if std::mem::take(&mut self.given) {
            self.components.retain(|c| !crate::look::PLACES.contains(&c.name()));
        }
    }
    /// `None` when it has no place yet.
    pub fn is_flat(&self) -> Option<bool> {
        if self.given {
            return None;
        }
        match (self.transform().is_some(), self.transform2().is_some()) {
            (true, _) => Some(false),
            (false, true) => Some(true),
            _ => None,
        }
    }
    /// Whether the world in which something of it is seen is flat. A component of a game can have any name, so only
    /// those of the engine tell.
    fn is_seen_flat(&self, types: &Types) -> Option<bool> {
        const DEEP: [&str; 4] = ["mesh", "light", "camera", "animator"];
        const FLAT: [&str; 7] = ["sprite", "sprite_animation", "tilemap", "shape2", "text2", "light2", "camera2"];
        let has = |names: &[&str]| names.iter().any(|name| self.get(name).is_some());
        let is_mesh = || types.mesh_types().iter().any(|own| self.get(own.name).is_some());
        if has(&DEEP) || is_mesh() { Some(false) } else { has(&FLAT).then_some(true) }
    }
    /// Whether it has something that only a flat world shows or moves.
    fn looks_flat(&self) -> bool {
        const FLAT: [&str; 4] = ["sprite", "sprite_animation", "tilemap", "parallax"];
        self.transform().is_none()
            && self.components.iter().any(|c| c.name().ends_with('2') || FLAT.contains(&c.name()))
    }
}

/// A scene or a prefab, ready to be copied into a world.
#[derive(Clone, Default)]
pub(crate) struct Template {
    pub file: String,
    pub pieces: Vec<Piece>,
    /// Only looked into, so its order does not matter.
    pub by_name: HashMap<String, usize>,
    /// Names of entities that others have to supply.
    pub needs: BTreeSet<String>,
    pub faults: Vec<Fault>,
    pub warnings: Vec<Fault>,
    /// All files that it depends on, and itself.
    pub uses: BTreeSet<String>,
    /// How many component types there were. With more of them a fault can be gone.
    pub types: usize,
    /// The most files of layers inside each other, from this one on. Cached descendants still count.
    pub depth: usize,
    /// The bytes that have been copied to make it.
    pub copied: usize,
}

impl Template {
    /// Whether a component has brought this piece, or one around it.
    pub fn is_made(&self, piece: &Piece) -> bool {
        let around = |piece: &&Piece| piece.around.map(|at| &self.pieces[at]);
        std::iter::successors(Some(piece), around).any(|piece| piece.made.is_some())
    }
    pub fn find(&self, name: &str) -> Option<&Piece> {
        self.by_name.get(name).map(|at| &self.pieces[*at])
    }
    fn add(&mut self, piece: Piece) {
        if !piece.gone {
            self.by_name.insert(piece.name.clone(), self.pieces.len());
        }
        self.pieces.push(piece);
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.pieces.iter().filter(|p| !p.gone && !p.name.is_empty()).map(|piece| piece.name.as_str())
    }
}

/// `player` and `gun` are `player.gun`. The root of a prefab has no name.
pub(crate) fn join(around: &str, name: &str) -> String {
    if around.is_empty() { name.to_owned() } else { format!("{around}.{name}") }
}

/// Where the table of an entity stands, which decides what else it can say.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// Below `[entities]`.
    Entity,
    /// Below `[parts]`.
    Part,
    /// The top of a prefab file.
    Root,
    /// What a program gives to `spawn`.
    Spawned,
}

pub(crate) struct Builder<'a> {
    pub scenes: &'a Scenes,
    pub types: &'a Types,
    pub advise: bool,
    /// The files that are being built, to notice a circle.
    pub stack: Vec<String>,
    /// It has a fault because of too many entities.
    is_full: bool,
    /// How many entities fit.
    most: usize,
    /// What the game needs for this file without any layer is free.
    own: usize,
    /// The files of the game that are counted in `most` and `own`.
    counted: BTreeSet<String>,
    /// Whether layers have changed something, so that there is a limit for everything.
    is_limited: bool,
    inside: Inside,
    pub out: Template,
}

/// Where to find the parts of an entity and the copies of a list, for the first pieces of a template.
#[derive(Default)]
struct Inside {
    count: usize,
    parts: HashMap<usize, Vec<usize>>,
    /// By the name without a number.
    lists: HashMap<String, Vec<usize>>,
}

impl<'a> Builder<'a> {
    pub fn new(scenes: &'a Scenes, types: &'a Types, path: &str, stack: &[String], advise: bool) -> Self {
        let mut stack = stack.to_vec();
        stack.push(path.to_owned());
        let out = Template {
            file: path.to_owned(),
            uses: [path.to_owned()].into(),
            types: types.names().count(),
            depth: usize::from(scenes.is_layered(path)),
            ..Template::default()
        };
        let inside = Inside::default();
        Self {
            scenes,
            types,
            advise,
            stack,
            is_full: false,
            most: MOST,
            own: 0,
            counted: BTreeSet::new(),
            is_limited: false,
            inside,
            out,
        }
    }

    /// Bound what the layers add to a file. `own` is what the game has there.
    pub fn limit(&mut self, own: Option<Arc<Template>>) {
        self.is_limited = true;
        self.most = MORE;
        self.count(own);
    }

    /// What the game has by itself does not count.
    fn count(&mut self, own: Option<Arc<Template>>) {
        if let Some(own) = own {
            self.most += own.pieces.len();
            self.own = self.own.saturating_add(own.copied);
            self.counted.extend(own.uses.iter().cloned());
        }
    }

    fn fault(&mut self, file: &File, at: u32, cause: impl std::fmt::Display, fix: impl Into<String>) {
        if !self.has_enough() {
            self.out.faults.push(self.scenes.fault(file, at, cause, fix));
        }
    }
    // A substituted table can give unrelated fields the same offset.
    fn fault_at(&mut self, file: &File, node: &Node, at: u32, cause: impl std::fmt::Display, fix: impl Into<String>) {
        if !self.has_enough() {
            let (file, at) = self.scenes.source(file, at, Some(node));
            self.out.faults.push(file.fault(at, cause, fix));
        }
    }
    fn warn(&mut self, file: &File, at: u32, cause: impl std::fmt::Display, fix: impl Into<String>) {
        if !self.is_limited || self.out.warnings.len() < FAULTS {
            self.out.warnings.push(self.scenes.fault(file, at, format!("{}{cause}", crate::WARNING), fix));
        }
    }
    /// Many mistakes times many names are too much work.
    fn has_enough(&self) -> bool {
        self.is_limited && self.out.faults.len() >= FAULTS
    }

    pub fn prefab(mut self, file: &File) -> Template {
        self.reserve_copies(file, 0, || crate::add::dependency(&file.path));
        let root = &file.root;
        self.words(file, Role::Root);
        match root.get("extends") {
            Some(base) => self.embed(file, None, "", base),
            None => self.out.add(Piece::default()),
        }
        self.out.pieces[0].prefab = None;
        self.body(file, 0, root, Role::Root);
        self.finish(file);
        self.out
    }

    pub fn scene(mut self, file: &Arc<File>) -> Template {
        self.reserve_copies(file, 0, || crate::add::dependency(&file.path));
        let mut order = Vec::new();
        let _ = self.includes(file, &mut Vec::new(), &mut order);
        // A layer can include a scene of the game. The ones that include others come later.
        if let Some(stock) = self.scenes.stock(self.types).filter(|_| self.is_limited) {
            for (file, _) in order.iter().rev().skip(1) {
                if !self.counted.contains(&file.path) {
                    self.count(stock.template_in(self.types, &file.path, &[]));
                }
            }
        }
        // Which file has introduced an entity.
        let mut owners: HashMap<String, usize> = HashMap::new();
        for (i, (file, sees)) in order.iter().enumerate() {
            if file.path != self.out.file
                && !self.reserve_copies(file, file.root.at, || crate::add::declaration(&file.root))
            {
                break;
            }
            self.words(file, Role::Entity);
            if let Some(names) = self.scenes.recreated(&file.path) {
                for name in names {
                    self.remove_all(name);
                }
            }
            let Some(entities) = file.root.get("entities") else { continue };
            let Some(table) = entities.table() else {
                self.fault_at(
                    file,
                    entities,
                    entities.key,
                    "`entities` has to be a table by name",
                    "write `[entities.player]`",
                );
                continue;
            };
            for (name, node) in self.in_order(None, table) {
                if let Some(&owner) = owners.get(name).filter(|&&owner| owner != i && !sees.contains(&owner)) {
                    let owner = &order[owner].0.path;
                    let cause = format!("`{name}` is in {owner} too");
                    self.fault_at(
                        file,
                        node,
                        node.key,
                        cause,
                        "rename one of them, or include that file here to change it",
                    );
                    continue;
                }
                let before = self.out.pieces.len();
                self.entity(file, None, name, node);
                for piece in &self.out.pieces[before..] {
                    owners.entry(piece.name.clone()).or_insert(i);
                }
            }
        }
        for (file, _) in &order {
            for (name, at) in self.list_of_names(file, "remove") {
                if self.has_enough() {
                    break;
                }
                if !self.remove_all(&name) && !self.scenes.cleared(file, at) {
                    let fix = closest(&name, self.out.names());
                    self.fault(file, at, format!("there is no entity `{name}` to remove"), fix);
                }
            }
        }
        self.finish(file);
        // What one of its files needs, another one has.
        let Template { needs, by_name, .. } = &mut self.out;
        needs.retain(|name| !by_name.contains_key(name));
        self.out
    }

    /// What it includes, each once and before the one that includes it.
    fn includes(
        &mut self,
        file: &Arc<File>,
        above: &mut Vec<String>,
        order: &mut Vec<(Arc<File>, BTreeSet<usize>)>,
    ) -> Option<usize> {
        // With this one there would be more.
        if self.is_limited && self.scenes.layered_in(above) >= DEEPEST {
            self.fault(file, 0, "more than 64 nested scene includes", "use fewer nested scenes");
            return None;
        }
        above.push(file.path.clone());
        let mut sees = BTreeSet::new();
        let scenes = self.scenes;
        'includes: for (said, at) in self.list_of_names(file, "include") {
            let names = included(scenes, file, &said);
            if names.is_empty() {
                self.includes_nothing(file, at, &said);
            }
            let is_pattern = said.contains('*');
            let mut in_circle = false;
            for name in names {
                let path = Kind::Scene.path(name);
                if above.contains(&path) {
                    let circle: Vec<&str> = above.iter().map(|path| short(path)).chain([name]).collect();
                    let cause = format!("scenes include each other: {}", circle.join(" > "));
                    let fix = if is_pattern {
                        format!("write the names that you mean in place of `{said}`")
                    } else {
                        "remove one of them".into()
                    };
                    // One of a whole folder is enough to see what is wrong.
                    if !std::mem::replace(&mut in_circle, is_pattern) {
                        self.fault(file, at, cause, fix);
                    }
                    continue;
                }
                let Some(other) = scenes.files.get(&path) else {
                    let fix = closest(name, scenes.names_of(Kind::Scene));
                    self.fault(file, at, format!("there is no scene `{name}`"), fix);
                    continue;
                };
                if !self.dependency(file, at, &path) {
                    break 'includes;
                }
                // Keep indices in the transitive sets. Each file path only
                // needs to be copied into the template once.
                let index = order
                    .iter()
                    .position(|(known, _)| known.path == path)
                    .or_else(|| self.includes(other, above, order));
                if self.is_full {
                    break 'includes;
                }
                if let Some(index) = index {
                    sees.extend(&order[index].1);
                    sees.insert(index);
                }
            }
        }
        above.pop();
        order.push((file.clone(), sees));
        Some(order.len() - 1)
    }

    /// No file is there yet, or the last one is gone: that is no mistake, or nobody could begin with the folder, or take
    /// its last file away while the game runs.
    fn includes_nothing(&mut self, file: &File, at: u32, said: &str) {
        if said.contains("**") {
            let fix = "one `*` is any text without a `/`: `props/*` is one folder, `props/*/*` the folders in it";
            return self.fault(file, at, format!("`{said}` has two `*` side by side"), fix);
        }
        if !self.advise {
            return;
        }
        let known: BTreeSet<String> =
            self.scenes.scenes().filter_map(|name| Some(format!("{}/*", name.rsplit_once('/')?.0))).collect();
        let fix = match closest(said, known.iter().map(String::as_str).filter(|known| *known != said)) {
            advice if advice.starts_with("did") => advice,
            _ => format!("write a file such as {}, or take it out", Kind::Scene.path(&said.replace('*', "one"))),
        };
        self.warn(file, at, format!("`{said}` finds no other scene"), fix);
    }

    /// Check the keys at the top of a file.
    fn words(&mut self, file: &File, role: Role) {
        for (name, _) in self.list_of_names(file, "needs") {
            self.out.needs.insert(name);
        }
        if self.advise {
            let own = file.root.get("values").and_then(Node::table).into_iter().flatten();
            for (name, node) in own.filter(|(name, _)| !file.used.contains(*name)) {
                self.warn(
                    file,
                    node.key,
                    format!("the value `{name}` is not used"),
                    format!("write `\"${name}\"`, or delete it"),
                );
            }
        }
        if role == Role::Root {
            return;
        }
        for (key, node) in file.root.table().into_iter().flatten() {
            if SCENE_WORDS.contains(&key.as_str()) {
                continue;
            }
            let fix = match closest(key, SCENE_WORDS.into_iter()) {
                advice if advice.starts_with("did") => advice,
                _ if node.table().is_some() => format!("an entity is written as `[entities.{key}]`"),
                advice => advice,
            };
            self.fault_at(file, node, node.key, format!("a scene has no `{key}`"), fix);
        }
        if let Some(floor) = file.root.get("floor").filter(|floor| !floor.value().is_number()) {
            self.fault_at(
                file,
                floor,
                floor.at,
                format!("expected a height, found {}", floor.shown()),
                "use a number of metres",
            );
        }
    }

    fn list_of_names(&mut self, file: &File, key: &str) -> Vec<(String, u32)> {
        let Some(node) = file.root.get(key) else { return Vec::new() };
        self.names_in(file, node, key)
    }
    fn names_in(&mut self, file: &File, node: &Node, key: &str) -> Vec<(String, u32)> {
        if node.is_null() {
            return Vec::new();
        }
        // One name alone is meant as a list of it.
        let single = node.text().map(|text| vec![(text.to_owned(), node.at)]);
        let list = node.list().and_then(|list| list.iter().map(|n| Some((n.text()?.to_owned(), n.at))).collect());
        single.or(list).unwrap_or_else(|| {
            let fix = format!("write `{key} = [\"name\"]`");
            self.fault_at(file, node, node.at, format!("expected a list of names, found {}", node.shown()), fix);
            Vec::new()
        })
    }

    /// Add the pieces of a prefab under a new name.
    fn embed(&mut self, file: &File, around: Option<usize>, name: &str, prefab: &Node) {
        let start = self.out.pieces.len();
        let base = self.base(file, prefab).filter(|base| {
            self.has_room(file, prefab.at, base.pieces.len())
                && self.reserve_copies(file, prefab.at, || crate::add::embedding(base, name.len()))
        });
        let Some(base) = base.filter(|base| !base.pieces.is_empty()) else {
            // Whatever its changes say cannot be checked, so they are not blamed.
            let broken = self.types.names().map(str::to_owned).collect();
            self.out.add(Piece { name: name.to_owned(), around, broken, ..Piece::default() });
            return;
        };
        self.out.pieces.reserve(base.pieces.len());
        for piece in &base.pieces {
            let mut piece = piece.clone();
            piece.take_back();
            piece.name = if piece.name.is_empty() { name.to_owned() } else { join(name, &piece.name) };
            piece.around = piece.around.map(|at| at + start).or(around);
            self.out.add(piece);
        }
        self.out.pieces[start].prefab = Some(short(&base.file).to_owned());
        self.out.needs.extend(base.needs.iter().cloned());
    }

    /// Count what is copied before it is, once there are layers. A program can spawn what it wants.
    fn reserve_copies(&mut self, file: &File, at: u32, bytes: impl FnOnce() -> usize) -> bool {
        if self.scenes.sources.is_none() || self.out.file.is_empty() {
            return true;
        }
        self.out.copied = self.out.copied.saturating_add(bytes());
        if !self.is_limited || self.scenes.copies_fit(&self.out.file, self.out.copied.saturating_sub(self.own)) {
            return true;
        }
        self.fault(
            file,
            at,
            "the expanded entities exceed the remaining mod budget",
            "use fewer placements or smaller components",
        );
        self.is_full = true;
        false
    }

    fn dependency(&mut self, file: &File, at: u32, path: &str) -> bool {
        if self.is_limited && self.is_full {
            return false;
        }
        if self.out.uses.contains(path) {
            return true;
        }
        if !self.reserve_copies(file, at, || crate::add::dependency(path)) {
            return false;
        }
        self.out.uses.insert(path.to_owned());
        true
    }

    fn placements_fit(&mut self, file: &File, at: u32, start: usize, extra: usize, paid: usize) -> bool {
        let made = self.out.pieces.len() - start;
        if !self.has_room(file, at, made.saturating_mul(extra)) {
            return false;
        }
        if self.scenes.sources.is_none() || extra <= paid {
            return true;
        }
        let size = crate::add::copy_cost(&self.out.pieces[start..], 8);
        self.reserve_copies(file, at, || size.saturating_mul(extra - paid))
    }

    fn has_room(&mut self, file: &File, at: u32, more: usize) -> bool {
        let count = self.out.pieces.len().saturating_add(more);
        let most = self.most;
        if count > most {
            let cause = format!("this makes {count} entities, and more than {most} do not fit in one file");
            self.fault(file, at, cause, "make fewer copies, or load several scenes");
            self.is_full = true;
        }
        count <= most
    }

    fn base(&mut self, file: &File, prefab: &Node) -> Option<Arc<Template>> {
        // Two uses in each file would double the work with every step.
        if self.out.depth > DEEPEST {
            return None;
        }
        let Some(name) = prefab.text() else {
            if !prefab.is_null() {
                let cause = format!("expected the name of a prefab, found {}", prefab.shown());
                self.fault_at(file, prefab, prefab.at, cause, "write `prefab = \"crate\"` for prefabs/crate.toml");
            }
            return None;
        };
        let path = Kind::Prefab.path(name);
        if !self.scenes.files.contains_key(&path) {
            let fix = match closest(name, self.scenes.names_of(Kind::Prefab)) {
                advice if advice.is_empty() => format!("write {path}"),
                advice => advice,
            };
            self.fault_at(file, prefab, prefab.at, format!("there is no prefab `{name}`"), fix);
            return None;
        }
        let above = self.scenes.layered_in(&self.stack);
        let is_here = self.stack.contains(&path);
        if !is_here && above + usize::from(self.scenes.is_layered(&path)) > DEEPEST {
            return self.too_deep(file, prefab);
        }
        // Also of one that cannot be read, or this would go on without it as if nothing was wrong.
        if !self.dependency(file, prefab.at, &path) {
            return None;
        }
        if is_here {
            let circle: Vec<&str> = self.stack.iter().map(|path| short(path)).chain([name]).collect();
            let cause = format!("prefabs contain each other: {}", circle.join(" > "));
            self.fault_at(file, prefab, prefab.at, cause, "remove one of them");
            return None;
        }
        let base = self.scenes.template_in(self.types, &path, &self.stack)?;
        for used in &base.uses {
            if !self.dependency(file, prefab.at, used) {
                return None;
            }
        }
        self.out.depth = self.out.depth.max(usize::from(self.scenes.is_layered(&self.out.file)) + base.depth);
        if above + base.depth > DEEPEST {
            return self.too_deep(file, prefab);
        }
        Some(base)
    }

    /// Another file can still use this one by itself, so what was cut short here must not be kept.
    fn too_deep(&mut self, file: &File, prefab: &Node) -> Option<Arc<Template>> {
        self.out.depth = DEEPEST + 1;
        self.fault_at(file, prefab, prefab.at, "more than 64 nested prefabs", "use fewer nested prefabs");
        None
    }

    /// Make an entity, or change one that is there already.
    fn entity(&mut self, file: &File, around: Option<usize>, name: &str, node: &Node) {
        let role = if around.is_some() { Role::Part } else { Role::Entity };
        if node.is_null() && around.is_some() {
            let full = join(&self.out.pieces[around.unwrap_or_default()].name, name);
            if !self.has_enough() && !self.remove_piece(&full) {
                self.fault_at(
                    file,
                    node,
                    node.key,
                    format!("there is no part `{full}` to remove"),
                    closest(&full, self.out.names()),
                );
            }
            return;
        }
        if node.is_null() {
            return;
        }
        if node.table().is_none() {
            let cause = format!("expected the components of `{name}`, found {}", node.shown());
            return self.fault_at(file, node, node.at, cause, "write `{ prefab = \"crate\" }`");
        }
        let id = name.split_once('v').is_some_and(|(a, b)| a.parse::<u32>().is_ok() && b.parse::<u32>().is_ok());
        if name.is_empty() || id || name.contains(['.', '/', '*', '#']) {
            let fix = if name.contains('.') {
                "a part is written as `parts.gun` inside its entity"
            } else {
                "use letters and digits"
            };
            return self.fault_at(file, node, node.key, format!("`{name}` cannot be the name of an entity"), fix);
        }
        if self.is_limited && self.is_full {
            return;
        }
        let prefix = around.map_or(0, |parent| self.out.pieces[parent].name.len());
        if !self.reserve_copies(file, node.key, || crate::add::part_name(prefix, name)) {
            return;
        }
        let full = around.map_or_else(|| name.to_owned(), |at| join(&self.out.pieces[at].name, name));
        if let Some(at) = self.out.by_name.get(&full).copied() {
            if let Some(prefab) = node.get("prefab") {
                let cause = format!("there is a `{full}` already{}", self.reason(&full));
                return self.fault_at(
                    file,
                    prefab,
                    prefab.key,
                    cause,
                    "without `prefab` this changes that one, or take another name",
                );
            }
            self.body(file, at, node, role);
            return self.place_again(file, at, node);
        }

        // `shutter` is all of `shutter-1`, `shutter-2` and so on, which a file below has made.
        self.look_inside();
        let listed = self.listed(&full);
        if means_all(node) && !listed.is_empty() {
            let has_all = |at: &usize| self.has_all(&self.out.pieces[*at], node);
            if listed.iter().all(has_all) {
                let size = || crate::add::declaration(node).saturating_mul(listed.len());
                if !self.reserve_copies(file, node.key, size) {
                    return;
                }
                return listed.into_iter().for_each(|at| self.body(file, at, node, role));
            }
            let first = &self.out.pieces[listed[0]].name;
            let cause = format!("`{full}` is a new one beside `{first}` and the others of its list");
            self.warn(file, node.key, cause, "to change all of them, name only what each of them has");
        }

        let start = self.out.pieces.len();
        if self.is_limited && !self.has_room(file, node.key, 1) {
            return;
        }
        // The number of the copies decides the name of the first, so look at `at` before.
        let several = makes_copies(node);
        let first = if several { format!("{full}-1") } else { full.clone() };
        if several && self.out.by_name.contains_key(&first) {
            let cause = format!("there is a `{first}` already, which is what the first copy of `{full}` is called");
            return self.fault_at(file, node, node.key, cause, "rename one of them");
        }
        match node.get("prefab") {
            Some(prefab) => self.embed(file, around, &first, prefab),
            None => self.out.add(Piece { name: first.clone(), around, ..Piece::default() }),
        }
        self.body(file, start, node, role);
        self.is_other_meant(file, start, name, node);
        let Some(at) = node.get("at") else { return };
        // Bound the expansion before computing or allocating any positions.
        let planned = if self.is_limited { place::copies(at).saturating_sub(1) } else { 0 };
        if planned > 0 && !self.placements_fit(file, at.at, start, planned, 0) {
            return;
        }
        // `{ line = 9, .. }` looks the same in both kinds of world, so what stands there decides.
        let likely = self.out.pieces[start..].iter().any(Piece::looks_flat);
        let read = match place::read(at, self.out.pieces[start].is_flat(), likely) {
            Ok(read) => read,
            Err(wrong) => return self.wrong_place(file, &full, wrong),
        };
        if !self.has_transform(file, at, read.flat) || self.placed_twice(file, node, read.flat) {
            return;
        }
        match read.places {
            Places::One(place) => put_at(&mut self.out.pieces[start], place, read.flat),
            Places::Many(places) => {
                let extra = places.len().saturating_sub(1);
                if (planned == 0 || extra > planned) && !self.placements_fit(file, at.at, start, extra, planned) {
                    return;
                }
                let made = self.out.pieces.len() - start;
                self.out.pieces[start].listed = true;
                if start < self.inside.count {
                    self.inside.lists.entry(full.clone()).or_default().push(start);
                }
                for (i, place) in places.iter().enumerate().skip(1) {
                    let name = format!("{full}-{}", i + 1);
                    if self.out.by_name.contains_key(&name) {
                        let cause = format!("there is a `{name}` already, which is what a copy of `{full}` is called");
                        return self.fault_at(file, node, node.key, cause, "rename one of them");
                    }
                    let shift = self.out.pieces.len() - start;
                    for from in start..start + made {
                        let mut piece = self.out.pieces[from].clone();
                        piece.name = format!("{name}{}", &piece.name[first.len()..]);
                        piece.around = piece.around.map(|at| if at >= start { at + shift } else { at });
                        self.out.add(piece);
                    }
                    put_at(&mut self.out.pieces[start + shift], *place, read.flat);
                }
                match places.first() {
                    Some(place) => put_at(&mut self.out.pieces[start], *place, read.flat),
                    None => drop(self.remove_piece(&first)),
                }
            }
        }
    }

    /// The tables of entities or parts, and first those that speak of a whole list, so that one of it can differ.
    fn in_order<'n>(
        &mut self,
        around: Option<usize>,
        table: &'n IndexMap<String, Node>,
    ) -> Vec<(&'n String, &'n Node)> {
        self.look_inside();
        let full = |name: &str| around.map_or_else(|| name.to_owned(), |at| join(&self.out.pieces[at].name, name));
        let (mut all, one): (Vec<_>, Vec<_>) =
            table.iter().partition(|(name, node)| means_all(node) && !self.listed(&full(name)).is_empty());
        all.extend(one);
        all
    }
    /// Bring [`Inside`] up to date with the pieces that have come since.
    fn look_inside(&mut self) {
        for (at, piece) in self.out.pieces.iter().enumerate().skip(self.inside.count) {
            crate::add::step(1);
            if let Some(around) = piece.around {
                self.inside.parts.entry(around).or_default().push(at);
            }
            if let Some((list, _)) = copy_number(&piece.name).filter(|_| piece.listed) {
                self.inside.lists.entry(list.to_owned()).or_default().push(at);
            }
        }
        self.inside.count = self.out.pieces.len();
    }
    /// All of the list that is called so: `crate-1`, `crate-2` and so on for `crate`. After [`look_inside`](Self::look_inside).
    fn listed(&self, name: &str) -> Vec<usize> {
        if self.out.by_name.contains_key(name) {
            return Vec::new();
        }
        let all = self.inside.lists.get(name).into_iter().flatten().copied();
        let mut all: Vec<usize> = all.filter(|at| !self.out.pieces[*at].gone).collect();
        all.sort_unstable();
        all
    }
    /// One, or all of a list.
    fn remove_all(&mut self, name: &str) -> bool {
        self.look_inside();
        let all: Vec<String> = self.listed(name).into_iter().map(|at| self.out.pieces[at].name.clone()).collect();
        let mut any = self.remove_piece(name);
        if !all.is_empty() {
            self.inside.lists.remove(name);
        }
        for name in all {
            any |= self.remove_piece(&name);
        }
        any
    }
    /// Whether an entity has everything that a table names.
    fn has_all(&self, other: &Piece, node: &Node) -> bool {
        let parts = node.get("parts").and_then(Node::table).into_iter().flat_map(|parts| parts.keys());
        let mut parts = parts.map(|part| join(&other.name, part));
        let has = |key: &String| WORDS.contains(&key.as_str()) || other.get(key).is_some();
        parts.all(|part| self.out.by_name.contains_key(&part) || !self.listed(&part).is_empty())
            && node.table().is_some_and(|table| table.keys().all(has))
    }

    /// Why a name is taken, if the file does not show it plainly.
    fn reason(&self, name: &str) -> &'static str {
        let (base, _) = name.rsplit_once('-').unwrap_or_default();
        let copy = !base.is_empty() && is_copy_of(name, base) && !self.out.by_name.contains_key(base);
        if copy { ": it is one of several copies" } else { "" }
    }

    /// `at` in the table of an entity that exists moves it.
    fn place_again(&mut self, file: &File, piece: usize, node: &Node) {
        let Some(at) = node.get("at") else { return };
        let full = self.out.pieces[piece].name.clone();
        if self.is_limited && place::copies(at) > 1 {
            let cause = format!("`{full}` exists already, so it has only one place");
            return self.fault_at(file, at, at.at, cause, "use `at = [x, y, z]`");
        }
        match place::read(at, self.out.pieces[piece].is_flat(), false) {
            Err(wrong) => self.wrong_place(file, &full, wrong),
            Ok(read) => match read.places {
                Places::One(place) => {
                    if self.has_transform(file, at, read.flat) && !self.placed_twice(file, node, read.flat) {
                        put_at(&mut self.out.pieces[piece], place, read.flat);
                    }
                }
                Places::Many(_) => {
                    let cause = format!("`{full}` exists already, so it has only one place");
                    self.fault_at(file, at, at.at, cause, "use `at = [x, y, z]`");
                }
            },
        }
    }
    fn wrong_place(&mut self, file: &File, name: &str, wrong: Vec<place::Wrong<'_>>) {
        for ((node, at), cause, fix) in wrong {
            self.fault_at(file, node, at, format!("{name}/at: {cause}"), fix);
        }
    }
    fn has_transform(&mut self, file: &File, at: &Node, flat: bool) -> bool {
        let name = if flat { Transform2::NAME } else { Transform::NAME };
        let known = self.types.contains(name);
        if !known {
            let cause = format!("`at` needs the component `{name}`, which this game does not have");
            self.fault_at(file, at, at.key, cause, "add `agentengine_scene::types(&mut types)` to the game");
        }
        known
    }
    fn placed_twice(&mut self, file: &File, node: &Node, flat: bool) -> bool {
        let name = if flat { Transform2::NAME } else { Transform::NAME };
        let Some(position) = node.get(name).and_then(|transform| transform.get("position")) else { return false };
        self.fault_at(file, position, position.key, "the place is given twice, here and by `at`", "keep one of them");
        true
    }

    /// Apply spawn changes and return the number of surviving prefab pieces.
    pub fn changes(&mut self, node: &Node) -> usize {
        let nowhere = File::parse("", Kind::Prefab, "", None);
        let original = self.out.pieces.len();
        self.out.pieces.iter_mut().for_each(Piece::take_back);
        self.body(&nowhere, 0, node, Role::Spawned);
        self.place_again(&nowhere, 0, node);
        // New parts are appended, even when reusing a removed name. Finishing
        // compacts the survivors in order, so the originals still come first.
        let inherited = self.out.pieces[..original].iter().filter(|piece| !piece.gone).count();
        self.finish(&nowhere);
        inherited
    }

    /// A part that is new, stands nowhere and has only what one beside it has too, under a name that is almost the same:
    /// `parts.gat.parts.bars` beside a `gate` with `bars`.
    fn is_other_meant(&mut self, file: &File, at: usize, name: &str, node: &Node) {
        let (Some(around), Some(table), true) = (self.out.pieces[at].around, node.table(), self.advise) else { return };
        if !means_all(node) {
            return;
        }
        self.look_inside();
        let beside = self.inside.parts.get(&around).into_iter().flatten().filter(|other| **other < at);
        let beside = beside.map(|other| &self.out.pieces[*other]).filter(|other| !other.gone);
        let known = beside.filter(|other| self.has_all(other, node));
        let known = known.map(|other| other.name.rsplit('.').next().unwrap_or(&other.name).to_owned());
        // Few mistakes are in the first letter, and a `belt` beside a `helm` is none.
        let known = known.filter(|other| other.chars().next() == name.chars().next());
        let known: Vec<String> = known.filter(|other| !are_siblings(name, other)).collect();
        let fix = closest(name, known.iter().map(String::as_str));
        if !table.is_empty() && fix.starts_with("did you mean") {
            let cause = format!("`{name}` is a new part, and has only what another one has too");
            self.warn(file, node.key, cause, fix);
        }
    }

    fn body(&mut self, file: &File, at: usize, node: &Node, role: Role) {
        let Some(table) = node.table() else {
            return self.fault_at(
                file,
                node,
                node.at,
                format!("expected components by name, found {}", node.shown()),
                "",
            );
        };
        let removals = table.get("remove").map(|node| self.names_in(file, node, "remove")).unwrap_or_default();
        // Without what the prefab brings a component starts afresh, so this comes before the changes.
        let (mut fields, mut copies) = (Vec::new(), Vec::new());
        let removed = removals.clone();
        for (path, place) in removals {
            if self.has_enough() {
                break;
            }
            if let Some(part) = path.strip_prefix("parts.") {
                // `parts.gun.parts.sight` as in the file, or `parts.gun.sight` as in the world.
                let full = join(&self.out.pieces[at].name, &part.replace(".parts.", "."));
                if !self.remove_all(&full) && !self.scenes.cleared(file, place) {
                    copies.push((full, place));
                }
            } else if path.contains('.') {
                fields.push((path, place));
            } else if !self.out.pieces[at].remove(&path)
                // It would get one by itself.
                && !(crate::look::PLACES.contains(&path.as_str()) && self.types.contains(&path))
                && !self.out.pieces[at].broken.contains(&path)
                && !self.scenes.cleared(file, place)
            {
                let known: Vec<&str> = self.out.pieces[at].components.iter().map(AnyComponent::name).collect();
                let fix = if self.out.by_name.contains_key(&path) {
                    format!(
                        "this takes components away; `remove = [\"{path}\"]` at the top of the scene takes the entity"
                    )
                } else {
                    closest(&path, known.into_iter())
                };
                self.fault(file, place, format!("there is no `{path}` to remove"), fix);
            }
        }
        for (key, node) in table {
            match (key.as_str(), role) {
                ("remove" | "parts", _) | ("prefab", Role::Entity | Role::Part) => {}
                ("at", Role::Entity | Role::Part | Role::Spawned) => {}
                ("extends" | "values" | "needs", Role::Root) => {}
                ("spawned", Role::Root) if node.value().is_boolean() => {}
                ("parent", Role::Entity) => match node.text() {
                    Some(name) => {
                        self.out.pieces[at].parent = Some((name.to_owned(), Target::Outside(String::new())));
                    }
                    None => {
                        let cause = format!("expected the name of an entity, found {}", node.shown());
                        self.fault_at(file, node, node.at, cause, "write `parent = \"ship\"`");
                    }
                },
                // The caller has dealt with it.
                ("parent", Role::Spawned) => {}
                (Origin::NAME, _) => {
                    self.fault_at(file, node, node.key, "`origin` is set by the engine", "leave it out");
                }
                (_, Role::Spawned) if node.is_null() => drop(self.out.pieces[at].remove(key)),
                _ => self.component(file, at, key, node, role),
            }
        }
        for (path, place) in &fields {
            if self.has_enough() {
                break;
            }
            self.remove_field(file, at, path, *place);
        }
        for maker in self.types.makers() {
            let is_it = |path: &str| path.split('.').next() == Some(maker);
            if table.contains_key(maker) || removed.iter().chain(&fields).any(|(path, _)| is_it(path)) {
                self.make(file, at, maker, table.get(maker).unwrap_or(node));
            }
        }
        if let Some(parts) = table.get("parts") {
            match parts.table() {
                Some(parts) => {
                    let parts = self.in_order(Some(at), parts);
                    parts.into_iter().for_each(|(name, node)| self.entity(file, Some(at), name, node));
                }
                None => {
                    let fix = "write `parts.gun = { prefab = \"gun\" }`";
                    self.fault_at(file, parts, parts.at, "`parts` has to be a table by name", fix);
                }
            }
        }
        // One of several copies that this very table makes.
        for (full, place) in copies {
            if !self.has_enough() && !self.remove_piece(&full) {
                let around = full.match_indices('.').rev().map(|(i, _)| full.split_at(i));
                let part = around.into_iter().find(|(part, _)| self.out.by_name.contains_key(*part));
                let fix =
                    match part.and_then(|(part, rest)| Some((part.strip_prefix(&self.out.pieces[at].name)?, rest))) {
                        Some((part, rest)) if !part.is_empty() => {
                            let part = part.trim_start_matches('.').replace('.', ".parts.");
                            format!("what a part has is removed with `parts.{part}.remove = [\"{}\"]`", &rest[1..])
                        }
                        _ => closest(&full, self.out.names()),
                    };
                self.fault(file, place, format!("there is no part `{full}` to remove"), fix);
            }
        }
    }

    /// The parts that a component brings, in place of those that it has brought before it changed.
    fn make(&mut self, file: &File, at: usize, maker: &'static str, node: &Node) {
        self.look_inside();
        let old = self.inside.parts.get(&at).into_iter().flatten().map(|part| &self.out.pieces[*part]);
        let old = old.filter(|piece| piece.made == Some(maker) && !piece.gone).map(|piece| piece.name.clone());
        for name in old.collect::<Vec<_>>() {
            self.remove_piece(&name);
        }
        let Some(parts) = self.out.pieces[at].get(maker).and_then(|component| self.types.parts(component)) else {
            return;
        };
        let name = join_path(&[&self.out.pieces[at].name, maker]);
        for Mistake { spot, cause, fix } in parts.mistakes {
            let place = file.spot(node, &spot);
            self.fault(file, place, format!("{}: {cause}", join_path(&[&name, &spot.path])), fix);
        }
        // Nobody has written these, so there is no advice for them.
        let advise = std::mem::take(&mut self.advise);
        for part in parts.list {
            let (place, start) = (file.spot(node, &part.spot), self.out.pieces.len());
            // A maker can repeat or expand its input. Its output was never
            // in the parsed file, so charge it before copying it into a Node.
            if !self.reserve_copies(file, place, || crate::add::bytes(&part.table)) {
                break;
            }
            self.entity(file, Some(at), &part.name, &Node::from_value(&part.table).moved(place, place));
            for piece in &mut self.out.pieces[start..] {
                piece.made = piece.made.or((piece.around == Some(at)).then_some(maker));
            }
            if self.is_full {
                break;
            }
        }
        self.advise = advise;
    }

    fn component(&mut self, file: &File, at: usize, key: &str, node: &Node, role: Role) {
        if !self.types.contains(key) {
            let fix = self.advice(key, node, role);
            let cause = match role {
                Role::Root if WORDS.contains(&key) => format!("a prefab file has no `{key}`"),
                Role::Part if key == "parent" => "a part belongs to the entity around it".into(),
                _ => format!("there is no component `{key}`"),
            };
            return self.fault_at(file, node, node.key, cause, fix);
        }
        let later = &self.scenes.later;
        let asked = later.count();
        let value = node.value();
        let room = match self.is_limited {
            true => self.scenes.copies_left(&self.out.file).saturating_add(self.own).saturating_sub(self.out.copied),
            false => usize::MAX,
        };
        let mut reader = Reader::strict().give(later.clone()).room(room);
        // A scene goes on loading. What a game gives to a spawn can still be refused.
        if !file.path.is_empty() {
            reader = reader.only_tell();
        }
        let piece = &mut self.out.pieces[at];
        if piece.broken.iter().any(|broken| broken == key) {
            return;
        }
        let had_links = piece.links.iter().any(|link| link.component == key);
        let mut before = None;
        match piece.get_mut(key) {
            Some(component) => {
                before = self.advise.then(|| component.item().to_save());
                component.item_mut().set_at(&[], &value, &mut reader);
            }
            None => match self.types.read(key, &value, &mut reader) {
                Some(component) => piece.set(component),
                None => piece.broken.push(key.to_owned()),
            },
        }
        let made = reader.made();
        let problems = reader.take_problems();
        let told = reader.take_told();
        if problems.is_empty() && (had_links || later.count() != asked) {
            let links = piece.get(key).map(|component| find_links(component, later)).unwrap_or_default();
            piece.links.retain(|link| link.component != key);
            piece.links.extend(links);
        }
        let name = join_path(&[&piece.name, key]);
        if made > 0 && !self.reserve_copies(file, node.key, || made) {
            return;
        }
        let piece = &self.out.pieces[at];
        let after = before.is_some().then(|| piece.get(key).map(|c| c.item().to_save())).flatten();
        for problem in problems {
            // It has the name of a value that does not exist, which is told already.
            if !file.path.is_empty() && node.below(&problem.path).is_null() {
                continue;
            }
            let (field, place) = node.problem(&problem.path, problem.key.as_deref());
            let path = join_path(&[&name, &problem.path]);
            let (cause, mut fix) = match problem.cause.as_str() {
                "is missing" => (format!("{path} is missing"), "give it a value".to_owned()),
                cause => (format!("{path}: {cause}"), problem.fix),
            };
            if let Some(field) = problem.key.filter(|_| problem.path.is_empty()) {
                let value = node.table().and_then(|all| all.get(field.as_str())).map(toml_text).unwrap_or_default();
                fix = self.types.elsewhere(key, &field, &value, fix);
            }
            if matches!(node.data, Data::Value(Value::Bool(false))) {
                fix = format!("to take a component away, write `remove = [\"{key}\"]`");
            }
            self.fault_at(file, field, place, cause, fix);
        }
        for problem in if self.advise { told } else { Vec::new() } {
            let (_, place) = node.problem(&problem.path, None);
            self.warn(file, place, format!("{}: {}", join_path(&[&name, &problem.path]), problem.cause), problem.fix);
        }
        if let (Some(before), Some(after)) = (before, after) {
            self.idle_change(file, &name, node, &before, &after);
        }
    }

    /// Tell of changes that say what is so already.
    fn idle_change(&mut self, file: &File, name: &str, node: &Node, before: &Value, after: &Value) {
        let fields = node.table().filter(|table| !table.is_empty() && before.is_object());
        let Some(fields) = fields else {
            if before == after {
                self.warn(file, node.key, format!("{name} is {} without this too", node.shown()), "leave it out");
            }
            return;
        };
        for (field, node) in fields {
            if before.get(field).is_some_and(|old| after.get(field) == Some(old)) {
                let cause = format!("{name}/{field} is {} without this too", node.shown());
                self.warn(file, node.key, cause, "leave it out");
            }
        }
    }

    /// For a key that is no component.
    fn advice(&self, key: &str, node: &Node, role: Role) -> String {
        match (key, role) {
            ("prefab", Role::Root) => return "a prefab is based on another one with `extends = \"name\"`".into(),
            ("extends", _) => return "an entity is based on a prefab with `prefab = \"name\"`".into(),
            ("entities", Role::Root) => return "entities inside of a prefab are `[parts.name]`".into(),
            ("at" | "parent", Role::Root) => return "say it where the prefab is used".into(),
            ("parent", Role::Part) => return "leave it out, or make it an entity of the scene".into(),
            ("lods", _) => return "coarser versions of a model are a rule in `assets/assets.toml`".into(),
            _ => {}
        }
        let words: &[&'static str] = if role == Role::Root { &PREFAB_WORDS } else { &WORDS };
        let known = self.types.names().filter(|name| *name != Origin::NAME).chain(words.iter().copied());
        let close = match closest(key, known) {
            close if close.starts_with("did") => close,
            close if role == Role::Root && node.table().is_some() => {
                format!("an entity inside of a prefab is `[parts.{key}]`; {close}")
            }
            close => format!("{close}; a new component is added in `fn types` of the game"),
        };
        self.types.elsewhere("", key, &toml_text(node), close)
    }

    /// `remove = ["target.who"]` empties an optional field, or takes a key out of a map.
    fn remove_field(&mut self, file: &File, at: usize, path: &str, place: u32) {
        let mut steps = path.split('.');
        let key = steps.next().unwrap_or_default();
        let steps: Vec<&str> = steps.collect();
        let piece = &mut self.out.pieces[at];
        if piece.broken.iter().any(|broken| broken == key) {
            return;
        }
        let known: Vec<&str> = piece.components.iter().map(AnyComponent::name).collect();
        let fix = closest(key, known.into_iter());
        let name = join_path(&[&piece.name, key]);
        let cleared = self.scenes.cleared(file, place);
        let Some(component) = piece.get_mut(key) else {
            if cleared {
                return;
            }
            return self.fault(file, place, format!("there is no `{key}` to remove `{path}` from"), fix);
        };
        let mut reader = Reader::strict().only_tell();
        let there = !steps.is_empty() && value_at(&component.item().to_save(), &steps).is_some_and(|v| !v.is_null());
        if cleared && !there {
            return;
        }
        component.item_mut().set_at(&steps, &Value::Null, &mut reader);
        let links = find_links(component, &self.scenes.later);
        piece.links.retain(|link| link.component != key);
        piece.links.extend(links);
        let problems = reader.take_problems();
        if let Some(problem) = problems.first() {
            let cause = format!("{name}: `{path}` cannot be removed: {}", problem.cause);
            self.fault(file, place, cause, "only optional fields and keys of maps can");
        } else if !there && self.advise {
            self.warn(file, place, format!("{name}: `{path}` is empty without this too"), "leave it out");
        }
    }

    /// Take away an entity and what is inside of it.
    fn remove_piece(&mut self, name: &str) -> bool {
        let Some(at) = self.out.by_name.get(name).copied() else { return false };
        self.look_inside();
        let mut gone = vec![at];
        while let Some(at) = gone.pop() {
            crate::add::step(1);
            self.out.pieces[at].gone = true;
            // Another one can have the name of a part that has gone before.
            if self.out.by_name.get(&self.out.pieces[at].name) == Some(&at) {
                self.out.by_name.remove(&self.out.pieces[at].name);
            }
            gone.extend(self.inside.parts.remove(&at).into_iter().flatten());
        }
        true
    }

    /// Put the names and references in order, and look at the whole.
    pub fn finish(&mut self, file: &File) {
        self.inside = Inside::default();
        if self.out.pieces.iter().any(|piece| piece.gone) {
            let mut places = vec![None; self.out.pieces.len()];
            let left = self.out.pieces.iter().enumerate().filter(|(_, piece)| !piece.gone);
            for (kept, (i, piece)) in left.enumerate() {
                places[i] = Some(kept);
                self.out.by_name.insert(piece.name.clone(), kept);
            }
            self.out.pieces.retain(|piece| !piece.gone);
            for piece in &mut self.out.pieces {
                piece.around = piece.around.and_then(|around| places[around]);
            }
        }
        let size = crate::add::references;
        if self.scenes.sources.is_some() && !self.out.file.is_empty() {
            let size = size(&self.out.pieces, &self.scenes.later);
            if !self.reserve_copies(file, file.root.at, || size) {
                return;
            }
        }
        let is_scene = file.kind == Kind::Scene && !file.path.is_empty();
        let mut missing = Vec::new();
        let (by_name, later) = (&self.out.by_name, &self.scenes.later);
        for piece in &mut self.out.pieces {
            if let Some((name, target)) = &mut piece.parent {
                *target = match resolve(&piece.name, name, |name| by_name.get(name).copied()) {
                    Some(at) => Target::Piece(at),
                    None => {
                        missing.push((piece.name.clone(), "parent".to_owned(), name.clone()));
                        Target::Outside(name.clone())
                    }
                };
            }
            for link in &mut piece.links {
                let path = || join_path(&[link.component, &link.path.join("/")]);
                for (handle, target) in &mut link.targets {
                    let name = later.name(*handle).unwrap_or_default();
                    *target = match resolve(&piece.name, &name, |name| by_name.get(name).copied()) {
                        Some(at) => Target::Piece(at),
                        None => {
                            missing.push((piece.name.clone(), path(), name.clone()));
                            Target::Outside(name)
                        }
                    };
                }
            }
        }
        if is_scene {
            if self.scenes.mapped.contains(&file.path) {
                // The map checks these names across all its scenes. A separate load still needs them first.
                self.out.needs.extend(missing.iter().map(|(_, _, name)| name.clone()));
            }
            missing.retain(|(_, _, name)| !self.out.needs.contains(name));
            for (entity, path, name) in &missing {
                if self.has_enough() {
                    break;
                }
                self.unknown_entity(file, entity, path, name);
            }
            self.circles(file);
            if self.advise && self.out.faults.is_empty() {
                self.look_at_places(file);
            }
        }
        // What has been said of places is only of those that somebody has written.
        self.give_places();
        if self.is_full {
            // Nobody can use it, and those that contain it would copy it again and again.
            self.out.pieces.truncate(1);
            self.out.by_name.retain(|_, at| *at == 0);
        }
    }

    /// What is shown stands at 0 if nobody says where, and so does what it is a part of. With a component that says so, code
    /// that moves it finds what it changes, in place of leaving it out without a word.
    fn give_places(&mut self) {
        let pieces = &mut self.out.pieces;
        let seen = pieces.iter().map(|piece| piece.is_flat().or_else(|| piece.is_seen_flat(self.types)));
        // Whether each is in a flat world. `None` is for a rule, which is nowhere.
        let mut flat: Vec<Option<bool>> = seen.collect();
        // The parts of an entity come after it.
        for at in (0..pieces.len()).rev() {
            if let Some(around) = pieces[at].around.filter(|around| *around < at) {
                flat[around] = flat[around].or(flat[at]);
            }
        }
        // A sound without a place is heard everywhere, and a layer of a parallax goes with the camera. Both take the place
        // of what they belong to, so all of that stays without one.
        let mut nowhere: Vec<bool> = pieces.iter().map(|piece| piece.placeless).collect();
        for start in 0..pieces.len() {
            let is_open = ["sound", "parallax"].iter().any(|name| pieces[start].get(name).is_some());
            let mut next = Some(start).filter(|_| is_open);
            // No `parent` leads in a circle for longer than this, which is a mistake that is told later.
            for _ in 0..pieces.len() {
                let Some(at) = next.filter(|at| pieces[*at].is_flat().is_none()) else { break };
                nowhere[at] = true;
                next = pieces[at].above();
            }
        }
        for at in 0..pieces.len() {
            // An effect can be in both, so what is around it decides.
            if pieces[at].get("emitter").is_some() {
                flat[at] = flat[at].or_else(|| flat[pieces[at].around?]);
            }
            let piece = &mut pieces[at];
            let place = match flat[at] {
                _ if piece.is_flat().is_some() || nowhere[at] => continue,
                Some(true) if self.types.contains(Transform2::NAME) => AnyComponent::new(Transform2::default()),
                Some(false) if self.types.contains(Transform::NAME) => AnyComponent::new(Transform::default()),
                _ => continue,
            };
            piece.set(place);
            piece.given = true;
        }
    }

    /// Say that a reference leads nowhere, at the place where it was written.
    pub fn unknown_entity(&mut self, file: &File, entity: &str, path: &str, name: &str) {
        let (component, rest) = path.split_once('/').unwrap_or((path, ""));
        let own = layers(self.scenes, &file.path, entity);
        // No table speaks of a part that a component has brought, so take the one that has the component.
        let above = std::iter::successors(Some(entity), |inner| inner.rsplit_once('.').map(|(above, _)| above));
        let around = above.filter(|_| own.is_empty()).find_map(|above| {
            let layer = layers(self.scenes, &file.path, above).into_iter().next()?;
            let cause = format!("{}: there is no entity `{name}`", join_path(&[entity, path]));
            Some(self.scenes.fault(layer.file, layer.node.key, cause, String::new()))
        });
        let found = own.into_iter().find_map(|layer| {
            let node = layer.node.get(component)?;
            // The text itself, which can be deeper than the part that is set as a whole.
            let place = find_text(node, rest, name)?;
            Some(self.scenes.fault(
                layer.file,
                place,
                format!("{}: there is no entity `{name}`", join_path(&[entity, path])),
                String::new(),
            ))
        });
        let mut fault = found
            .or(around)
            .unwrap_or_else(|| self.scenes.blame(Fault::new(format!("there is no entity `{name}`")).at(&file.path, 0)));
        let first = format!("{name}-1");
        fault.fix = if self.out.by_name.contains_key(&first) {
            format!("there are several, called `{first}`, `{name}-2` and so on")
        } else {
            let close = closest(name, self.out.names());
            let close = if close.is_empty() { close } else { format!("{close} ") };
            format!("{close}If the program or another scene makes it, add `needs = [\"{name}\"]`")
        };
        self.out.faults.push(fault);
    }

    /// `parent` must not lead back to the entity itself.
    fn circles(&mut self, file: &File) {
        // Those whose way to the top is known.
        let mut fine = vec![false; self.out.pieces.len()];
        let mut seen = vec![usize::MAX; self.out.pieces.len()];
        let mut faults = Vec::new();
        for start in 0..self.out.pieces.len() {
            let mut way = Vec::new();
            let mut next = Some(start);
            while let Some(at) = next.filter(|at| !fine[*at]) {
                if std::mem::replace(&mut seen[at], start) == start {
                    let names: Vec<&str> =
                        way.iter().chain([&at]).map(|at| self.out.pieces[*at].name.as_str()).collect();
                    let name =
                        way.iter().rev().find(|at| self.out.pieces[**at].parent.is_some()).copied().unwrap_or(at);
                    let layer = layers(self.scenes, &file.path, &self.out.pieces[name].name).into_iter();
                    let node = layer.filter_map(|layer| Some((layer.file, layer.node.get("parent")?.at))).next();
                    let cause = format!("entities are attached to each other: {}", names.join(" > "));
                    faults.extend(node.map(|(file, at)| self.scenes.fault(file, at, cause, "remove one `parent`")));
                    break;
                }
                way.push(at);
                next = self.out.pieces[at].above();
            }
            way.into_iter().for_each(|at| fine[at] = true);
        }
        self.out.faults.append(&mut faults);
    }

    /// Entities where nobody will find them, and two in one place.
    fn look_at_places(&mut self, file: &File) {
        let floor = file.root.get("floor").and_then(|floor| floor.value().as_f64());
        let own = |piece: &Piece| match (piece.transform(), piece.transform2()) {
            (Some(transform), _) => transform.matrix(),
            (None, Some(flat)) => Transform::at(Vec3::new(flat.position.x, flat.position.y, 0.)).matrix(),
            _ => Transform3D::IDENTITY,
        };
        let height = |piece: &Piece| {
            let (mut place, mut next) = (own(piece), piece.above());
            while let Some(above) = next.map(|at| &self.out.pieces[at]) {
                (place, next) = (own(above) * place, above.above());
            }
            f64::from(place.origin.y)
        };
        // Heights of a flat game are in units of its own.
        let below = |piece: &Piece| {
            let lowest = floor.or(piece.transform().map(|_| FLOOR));
            Some(height(piece)).filter(|height| lowest.is_some_and(|lowest| *height < lowest))
        };
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        let mut warnings = Vec::new();
        for (i, piece) in self.out.pieces.iter().enumerate() {
            // One warning is enough for all that hangs on it.
            let hangs = |piece: &Piece| piece.above().is_some_and(|at| below(&self.out.pieces[at]).is_some());
            if let Some(height) = below(piece).filter(|_| !hangs(piece)) {
                let cause = format!("`{}` is far below the world, at a height of {height}", piece.name);
                let fix = format!("correct its place, or set `floor = {}` at the top of the scene", height.floor());
                warnings.push((i, cause, fix));
            }
            if piece.around.is_some() || (piece.transform().is_none() && piece.transform2().is_none()) {
                continue;
            }
            // Copied and forgotten: the same thing at the same place.
            let looks = piece.prefab.clone().unwrap_or_else(|| {
                let others =
                    piece.components.iter().filter(|c| ![Transform::NAME, Transform2::NAME].contains(&c.name()));
                others.map(|c| format!("{}={}", c.name(), c.item().to_save())).collect::<Vec<_>>().join(",")
            });
            if looks.is_empty() {
                continue;
            }
            let text = |c: Option<&AnyComponent>| c.map(|c| c.item().to_save().to_string()).unwrap_or_default();
            let key = format!(
                "{looks}|{:?}|{}|{}",
                piece.parent.as_ref().map(|(name, _)| name),
                text(piece.get(Transform::NAME)),
                text(piece.get(Transform2::NAME))
            );
            if let Some(other) = seen.insert(key, i) {
                let cause = format!(
                    "`{}` is at the same place as `{}` and looks the same",
                    piece.name, self.out.pieces[other].name
                );
                warnings.push((i, cause, "move or delete one of them".to_owned()));
            }
        }
        for (i, cause, fix) in warnings {
            let layers = layers(self.scenes, &file.path, &self.out.pieces[i].name);
            let Some(layer) = layers.first() else { continue };
            let at = layer.node.get("at").or_else(|| layer.node.get(Transform::NAME)).map_or(layer.node.key, |n| n.key);
            let warning = self.scenes.fault(layer.file, at, format!("{}{cause}", crate::WARNING), fix);
            self.out.warnings.push(warning);
        }
    }
}

fn put_at(piece: &mut Piece, place: Place, flat: bool) {
    let old = piece.get(if flat { Transform2::NAME } else { Transform::NAME });
    let new = placed(old, place, flat);
    piece.set(new);
}

/// The transform of an entity after `at`.
pub(crate) fn placed(transform: Option<&AnyComponent>, place: Place, flat: bool) -> AnyComponent {
    let [x, y, z] = place.position.map(|n| n as f32);
    let scale = place.scale.unwrap_or(1.) as f32;
    if flat {
        let mut transform = transform.and_then(|t| t.get::<Transform2>()).copied().unwrap_or_default();
        transform.position = Vec2::new(x, y);
        // Adding nothing would turn -0 into 0.
        if place.turn != 0. {
            transform.degrees += place.turn as f32;
        }
        transform.scale *= f64::from(scale);
        return AnyComponent::new(transform);
    }
    let mut transform = transform.and_then(|t| t.get::<Transform>()).copied().unwrap_or_default();
    transform.position = Vec3::new(x, y, z);
    if place.turn != 0. {
        transform.rotation = Quat::from_euler(Vec3::new(0., place.turn.to_radians() as f32, 0.)) * transform.rotation;
    }
    transform.scale *= f64::from(scale);
    AnyComponent::new(transform)
}

/// Parts of a path, without those that are empty.
pub(crate) fn join_path(parts: &[&str]) -> String {
    parts.iter().filter(|part| !part.is_empty()).copied().collect::<Vec<_>>().join("/")
}

pub(crate) fn value_at<'v>(value: &'v Value, path: &[impl AsRef<str>]) -> Option<&'v Value> {
    path.iter().try_fold(value, |value, step| match value {
        Value::Object(map) => map.get(step.as_ref()),
        Value::Array(list) => list.get(step.as_ref().parse::<usize>().ok()?),
        _ => None,
    })
}

/// Where a text stands below a part of a value.
fn find_text(node: &Node, path: &str, text: &str) -> Option<u32> {
    fn search(node: &Node, text: &str) -> Option<u32> {
        match &node.data {
            Data::Table(table) => {
                table.iter().find_map(|(key, node)| if key == text { Some(node.key) } else { search(node, text) })
            }
            Data::List(list) => list.iter().find_map(|node| search(node, text)),
            Data::Value(value) => (value.as_str() == Some(text)).then_some(node.at),
        }
    }
    let inner = path.split('/').filter(|step| !step.is_empty()).try_fold(node, |node, step| match &node.data {
        Data::Table(table) => table.get(step),
        Data::List(list) => list.get(step.parse::<usize>().ok()?),
        Data::Value(_) => None,
    });
    search(inner.unwrap_or(node), text)
}

/// A value as a file would say it, for advice.
fn toml_text(node: &Node) -> String {
    if node.table().is_some() { "{ ... }".into() } else { node.shown() }
}

/// Whether two names tell two of a kind apart, such as `eye_l` and `eye_r`, `left-lamp` and `right-lamp`, `leg-1` and
/// `leg-2`: all words but one are the same, and that one is a side or a number.
fn are_siblings(one: &str, other: &str) -> bool {
    const SIDES: [&str; 12] =
        ["left", "right", "front", "back", "rear", "top", "bottom", "upper", "lower", "inner", "outer", "middle"];
    let words = |name: &str| name.split(['-', '_']).map(str::to_owned).collect::<Vec<_>>();
    let (one, other) = (words(one), words(other));
    let tells = |word: &str| word.len() == 1 || SIDES.contains(&word) || word.parse::<u32>().is_ok();
    let mut differ = one.iter().zip(&other).filter(|(a, b)| a != b);
    let first = differ.next().is_some_and(|(a, b)| tells(a) && tells(b));
    one.len() == other.len() && first && differ.next().is_none()
}
