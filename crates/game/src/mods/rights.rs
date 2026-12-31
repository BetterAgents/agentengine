//! What a mod may do: what `[code]` of its mod.toml asks for, if the game allows it.
//!
//! A right is a text with keys between `/`. `*` stands for any characters within one key. `**` can be the last key: then
//! the right is for what stands before it and for everything below that.
use super::manifest::Code;
use super::share::weight;
use super::table::{GAME, Known, Wish, no_mod, unnamed};
use crate::Mods;
use crate::any::AnyGame;
use crate::base::Base;
use agentengine_core::{Fault, Result, closest};
use agentengine_mods::Act;
use agentengine_reflect::{FieldShape, Kind, Reflect, Shape, Shapes, TypeKind, Value, exact, fits, json};
use agentengine_world::World;
use std::collections::BTreeSet;

#[cfg(test)]
mod tests;

/// More of them say nothing new about a mod.
const TOLD: usize = 8;
/// Of a path or a name in what a mod wants. The closest names are looked up for a wrong one, and that takes its time.
const LONGEST: usize = 512;
/// So many keys of a right at most. In a type that contains itself each two of them can take several times as long.
const KEYS: usize = 16;
/// Nobody looks for the closest one to a longer name while the game runs.
const SHORT: usize = 128;
/// Among `reads`: how many bodies the mod may still bring into play. It is no path of the state, and no game has to allow it.
pub(super) const BODIES: &str = "#bodies";
const VERBS: [&str; 5] = ["write", "spawn", "remove", "play", "tell"];

/// What a mod asks for and the game allows, checked against the game as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Rights {
    pub reads: Vec<String>,
    sends: Vec<String>,
    does: Vec<String>,
    answers: Vec<String>,
    /// The names of the commands of the game. None if they have no names.
    commands: Vec<&'static str>,
    /// What the engine does because of the paths.
    pub known: Known,
}

impl Rights {
    /// None at all, for whoever only asks what the engine says of some.
    pub fn none(base: &Base) -> Self {
        Self { known: Known::of(base.kind), ..Self::default() }
    }

    /// All that is wrong with what a mod asks for. Without a fault each right names something that exists.
    pub fn new(asks: &Code, allowed: &Mods, game: &dyn AnyGame, base: &Base) -> Result<Self, Vec<Fault>> {
        let mut shapes = Shapes::default();
        let commands = variants(&(base.kind.commands)(&mut shapes), &shapes);
        let state = (base.kind.shape)(&mut shapes);
        let world = world_at(game);
        world.check().map_err(|fault| vec![fault])?;
        let world = world.keys();
        let named = |name: &String| exact(&commands, name).map_or_else(|| name.clone(), str::to_owned);
        let mut rights = Self {
            reads: asks.reads.clone(),
            sends: asks.sends.iter().map(named).collect(),
            does: asks.does.clone(),
            answers: asks.answers.clone(),
            commands: commands.clone(),
            known: Known::of(base.kind),
        };
        let mut faults = Vec::new();
        let mut look = Look { base, state, shapes, world };
        for path in rights.reads.iter().filter(|path| *path != BODIES) {
            let whole = || Fault::new("nobody can read the whole state").fix("name the parts, such as `world/*/NAME`");
            let known = if path == "**" { Err(whole()) } else { look.path(path, false) };
            let right = known.and_then(|()| allow("read", path, allowed.reads.iter().copied()));
            faults.extend(right.err().map(|fault| about("reads", fault)));
        }
        for name in &rights.sends {
            let known = name.contains('*') || commands.contains(&name.as_str());
            let right = if known {
                allow("send", name, allowed.sends.iter().map(|name| exact(&commands, name).unwrap_or(name)))
            } else if commands.is_empty() {
                Err(Fault::new("the commands of this game have no names").fix("ask for `*`"))
            } else {
                Err(Fault::new(format!("there is no command `{name}`")).fix(closest(name, commands.iter().copied())))
            };
            faults.extend(right.err().map(|fault| about("sends", fault)));
        }
        for right in &rights.does {
            let known = look.act(right).and_then(|()| rights.check_table(right, allowed, world));
            let right = known.and_then(|()| allow("do", right, allowed.does.iter().copied()));
            faults.extend(right.err().map(|fault| about("does", fault)));
        }
        for name in &rights.answers {
            let right = check(name).and_then(|()| allow("answer", name, allowed.answers.iter().map(|(name, _)| *name)));
            faults.extend(right.err().map(|fault| about("answers", fault)));
        }
        // `a/**` is all of `a`, and that is one value.
        for path in &mut rights.reads {
            path.truncate(path.strip_suffix("/**").map_or(path.len(), str::len));
        }
        faults.truncate(TOLD);
        if faults.is_empty() { Ok(rights) } else { Err(faults) }
    }

    pub fn may_answer(&self, name: &str) -> bool {
        self.answers.iter().any(|own| holds(own, name))
    }

    pub fn answers_any(&self) -> bool {
        !self.answers.is_empty()
    }

    /// Whether what a save says that it has read is still for it.
    pub fn may_read(&self, path: &str) -> bool {
        self.reads.iter().any(|own| holds(own, path))
    }

    /// Whether one of its rights stands for this path or for something around it.
    pub fn sees(&self, path: &str) -> bool {
        if path.len() > LONGEST {
            return false;
        }
        let keys: Vec<_> = path.split('/').collect();
        self.reads.iter().any(|own| {
            let count = own.split('/').count();
            count <= keys.len() && fit(own, &keys[..count], false)
        })
    }

    /// For how many requests this one counts, because each right of its kind is compared with it.
    pub fn weight(&self, act: &Act) -> usize {
        let of = |list: &[String]| weight(list.iter().map(String::len).sum());
        match act {
            Act::Send(_) => of(&self.sends),
            _ => of(&self.does),
        }
    }

    fn writes(&self) -> impl Iterator<Item = &str> + Clone {
        self.does.iter().filter_map(|right| right.strip_prefix("write:"))
    }

    /// Whether this right is enough for a component that a right has to name.
    fn names(&self, right: &str, path: &str, world: Option<&[String]>) -> bool {
        // `**` can stand for a component too.
        let one = component(path, world).filter(|one| self.known.is_named(one));
        one.is_none_or(|one| component(right, world) == Some(one))
    }

    /// Whether any mod can have a right for just this.
    fn may_ask(&self, right: &str, world: Option<&[String]>) -> Result<()> {
        let Some(path) = right.strip_prefix("write:") else { return Ok(()) };
        match component(path, world).and_then(|one| Some((one, self.known.is_refused(one)?))) {
            Some((one, why)) => Err(no_mod(one, why)),
            None => Ok(()),
        }
    }

    /// Whether the engine lets a mod have a right for just this, and those of the game around it name what has to be named.
    /// If the game has none around it, that is another mistake.
    pub fn check_table(&self, right: &str, allowed: &Mods, world: Option<&[String]>) -> Result<()> {
        self.may_ask(right, world)?;
        let Some(path) = right.strip_prefix("write:") else { return Ok(()) };
        let around = allowed.does.iter().copied().filter(|own| covers(own, right));
        if around.clone().next().is_none() {
            return Ok(());
        }
        let named = around.filter(|own| self.names(own, right, world));
        if named.clone().next().is_none() {
            return Err(unnamed(path, component(path, world).unwrap_or_default()).fix(GAME));
        }
        self.known.check_right(path, named.filter_map(|own| own.strip_prefix("write:")))
    }

    /// Whether a mod can write at this path because of one right of the game, both without the verb.
    pub fn gives(&self, path: &str, right: &str, world: Option<&[String]>) -> bool {
        let is_refused = component(path, world).is_some_and(|one| self.known.is_refused(one).is_some());
        !is_refused && self.names(right, path, world) && self.known.gives(path, right)
    }

    /// Whether anything can come of this right, see [`Known::check_use`].
    pub fn check_use(&self, right: &str, plays: bool, world: Option<&[String]>) -> Result<()> {
        let Some(path) = right.strip_prefix("write:") else { return Ok(()) };
        let key = |world: &[String]| path.split('/').nth(world.len() + 2);
        self.known.check_use(path, component(path, world).map(|one| (one, world.and_then(key))), plays)
    }

    /// What somebody asks who looks at what a write does. The path itself was allowed before.
    pub fn grants(&self, wish: &Wish<'_>, world: Option<&[String]>) -> bool {
        match wish {
            Wish::Plays => self.does.iter().any(|right| right == "play"),
            Wish::Names(path) => {
                let keys: Vec<_> = path.split('/').collect();
                self.writes().any(|own| fit(own, &keys, false) && self.names(own, path, world))
            }
            Wish::Reaches { label, moves } => {
                let Some(world) = world else { return false };
                let has_part = |own: &str| {
                    let (keys, deep) = split(own);
                    let mut wanted = world.iter().map(String::as_str).chain([*label]);
                    (deep || keys.len() > world.len()) && keys.iter().zip(&mut wanted).all(|(own, key)| fits(own, key))
                };
                self.writes().any(has_part) || !moves && self.reads.iter().any(|own| has_part(own))
            }
        }
    }

    /// What to say if [`allow`](Self::allow) has refused this. A right helps nobody who has written a name that the game does
    /// not have, so then it says which name was meant. That takes its time.
    pub fn advise(&self, act: &Act, refused: Fault, game: &dyn AnyGame, base: &Base) -> Fault {
        let right = match act {
            Act::Write { path, .. } => format!("write:{}", path.trim_matches('/')),
            Act::Spawn { prefab, .. } => format!("spawn:{prefab}"),
            Act::Send(command) => {
                let name = command_name(command);
                if self.commands.is_empty() || name.len() > SHORT || exact(&self.commands, name).is_some() {
                    return refused;
                }
                let fix = closest(name, self.commands.iter().copied());
                return Fault::new(format!("there is no command `{name}`")).fix(fix);
            }
            _ => return refused,
        };
        if right.len() > SHORT {
            return refused;
        }
        let mut shapes = Shapes::default();
        let state = (base.kind.shape)(&mut shapes);
        let world = world_at(game);
        Look { base, state, shapes, world: world.keys() }.act(&right).err().unwrap_or(refused)
    }

    /// Whether it may do this. The game still says whether it can be done. `world` has the keys to that of the game.
    pub fn allow(&self, act: &Act, world: Option<&[String]>) -> Result<()> {
        let one = |verb: &str, name: &str| {
            if name.len() > LONGEST {
                return Err(
                    Fault::new(format!("a name to {verb} has more than {LONGEST} bytes")).fix("use a short one")
                );
            }
            let own = self.does.iter().filter_map(|right| right.strip_prefix(verb)?.strip_prefix(':'));
            let keys: Vec<_> = name.split('/').collect();
            let mut own_fits = own.clone().filter(|own| fit(own, &keys, false)).peekable();
            let is_there = own_fits.peek().is_some();
            if verb != "write" && is_there || own_fits.any(|own| verb == "write" && self.names(own, name, world)) {
                return Ok(());
            }
            if is_there {
                return Err(unnamed(name, component(name, world).unwrap_or_default()));
            }
            let fault = Fault::new(format!("it may not {verb} `{name}`"));
            Err(fault.fix(format!("write `{verb}:{name}` into `does` of its mod.toml, if the game allows that")))
        };
        let word = |verb: &str, what: &str| {
            if self.does.iter().any(|right| right == verb) {
                return Ok(());
            }
            Err(Fault::new(format!("it may not {what}")).fix(format!("write `{verb}` into `does` of its mod.toml")))
        };
        match act {
            Act::Send(command) => {
                let name = command_name(command);
                if name.len() > LONGEST {
                    let fault = Fault::new(format!("the name of a command has at most {LONGEST} bytes"));
                    return Err(fault.fix("send one of the commands of the game"));
                }
                let name = exact(&self.commands, name).unwrap_or(if self.commands.is_empty() { "" } else { name });
                if self.sends.iter().any(|own| fits(own, name)) {
                    return Ok(());
                }
                let fault = Fault::new(format!("it may not send the command `{name}`"));
                Err(fault.fix(format!("write `{name}` into `sends` of its mod.toml, if the game allows that")))
            }
            Act::Write { path, .. } => {
                let path = path.trim_matches('/');
                one("write", path)?;
                is_part(path, world)?;
                if component(path, world).is_some() {
                    return Ok(());
                }
                let keys: Vec<_> = path.split('/').collect();
                self.known.check(&keys, self.writes().filter(|own| fit(own, &keys, false)))
            }
            Act::Spawn { prefab, .. } => one("spawn", prefab),
            Act::Remove { entity } => one("remove", entity),
            Act::Play { sound, .. } => {
                if sound.len() > LONGEST || sound.contains(agentengine_assets::hidden) {
                    let fault = Fault::new(format!("the name of a sound has at most {LONGEST} visible bytes"));
                    return Err(fault.fix("use the name of its file"));
                }
                word("play", "play sounds")
            }
            Act::Tell(_) => word("tell", "write into the log"),
        }
    }
}

fn or(text: String, other: &str) -> String {
    if text.is_empty() { other.to_owned() } else { text }
}

fn command_name(command: &Value) -> &str {
    match command {
        Value::String(name) => name,
        Value::Object(one) if one.len() == 1 => one.keys().next().map_or("", String::as_str),
        _ => "",
    }
}

pub(super) fn about(list: &str, fault: Fault) -> Fault {
    Fault { cause: format!("`{list}` in its mod.toml: {}", fault.cause), ..fault }
}

/// What the player says yes to: these bytes with these rights, under this name.
pub(super) fn digest(name: &str, code: &Code, wasm: &[u8]) -> String {
    let mut code = code.clone();
    for list in [&mut code.reads, &mut code.sends, &mut code.does, &mut code.answers] {
        list.sort();
    }
    let Code { file: _, reads, sends, does, answers, every } = code;
    let text = json!([reads, sends, does, answers, every]).to_string();
    let mut hash = blake3::Hasher::new();
    hash.update(b"AMOD2-code");
    for part in [name.as_bytes(), text.as_bytes(), wasm] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().to_hex().to_string()
}

/// Whether the game lets mods do this.
fn allow<'a>(verb: &str, right: &str, allowed: impl Iterator<Item = &'a str> + Clone) -> Result<()> {
    if allowed.clone().any(|own| covers(own, right)) {
        return Ok(());
    }
    let fix = or(closest(right, allowed), "the game has to name it in `settings.mods`");
    Err(Fault::new(format!("this game lets no mod {verb} `{right}`")).fix(fix))
}

pub(super) fn split(right: &str) -> (Vec<&str>, bool) {
    let mut keys: Vec<_> = right.split('/').collect();
    let deep = keys.last() == Some(&"**");
    keys.truncate(keys.len() - usize::from(deep));
    (keys, deep)
}

/// Whether everything that `inner` stands for is in `outer`. A `*` takes a `*` of the other like any character.
pub(super) fn covers(outer: &str, inner: &str) -> bool {
    // Of what is done only the part behind the verb has keys, so there `**` can be the only one.
    let (outer, inner) = match (outer.split_once(':'), inner.split_once(':')) {
        (Some((verb, outer)), Some((own, inner))) if verb == own && VERBS.contains(&verb) => (outer, inner),
        _ => (outer, inner),
    };
    let (inner, all) = split(inner);
    fit(outer, &inner, all)
}

/// Whether this right is for what has this name or path.
pub(super) fn holds(right: &str, name: &str) -> bool {
    fit(right, &name.split('/').collect::<Vec<_>>(), false)
}

fn fit(outer: &str, keys: &[&str], all: bool) -> bool {
    let (outer, deep) = split(outer);
    let long = if deep { keys.len() >= outer.len() } else { keys.len() == outer.len() && !all };
    long && outer.iter().zip(keys).all(|(pattern, key)| fits(pattern, key))
}

/// Whether it is written as a right.
pub(super) fn check(right: &str) -> Result<()> {
    let (keys, _) = split(right);
    if keys.len() > KEYS {
        return Err(Fault::new(format!("`{right}` has more than {KEYS} keys")).fix("end it with `**` before that"));
    }
    if keys.iter().any(|key| key.is_empty()) {
        return Err(Fault::new(format!("`{right}` has an empty key")).fix("write one `/` between two keys"));
    }
    if keys.iter().any(|key| key.contains("**")) {
        return Err(Fault::new(format!("`**` in `{right}` is not its last key")).fix("write `*` for one key"));
    }
    Ok(())
}

/// Whoever writes a whole entity or a whole world could make and remove entities without the right to do that. Without a
/// `world` there is none, which only [`Site::Nowhere`] says.
fn is_part(path: &str, world: Option<&[String]>) -> Result<()> {
    let keys: Vec<_> = path.split('/').collect();
    let Some(world) = world else { return Ok(()) };
    let inside = keys.iter().zip(world).all(|(key, own)| fits(key, own));
    if !inside || keys.len() >= world.len() + 2 {
        return Ok(());
    }
    let fix = format!("name a component, such as `{}/*/NAME`", world.join("/"));
    Err(Fault::new(format!("`{path}` is no part of an entity")).fix(fix))
}

/// The key of the component in a path into the world, or in a right for one.
pub(super) fn component<'a>(path: &'a str, world: Option<&[String]>) -> Option<&'a str> {
    let world = world?;
    let mut keys = path.trim_start_matches("write:").split('/');
    let inside = world.iter().all(|own| keys.next().is_some_and(|key| fits(key, own)));
    keys.nth(1).filter(|_| inside)
}

/// Where the world of a game is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Site {
    /// The keys to it, also if the game does not say that it has one.
    At(Vec<String>),
    #[default]
    Nowhere,
    /// The game has one that was not found, or the search has ended before its end. Nobody can tell then which paths lead
    /// into it, so no code of a mod may run.
    Unknown,
}

impl Site {
    pub fn keys(&self) -> Option<&[String]> {
        if let Self::At(keys) = self { Some(keys) } else { None }
    }
    /// Why no code may run, if none may.
    pub fn check(&self) -> Result<()> {
        if *self != Self::Unknown {
            return Ok(());
        }
        Err(Fault::new("nobody can tell where in the state the world of this game is, so no code of mods runs").fix(
            format!("keep the world in a field at most {DEEP} keys deep, and large maps farther down than the world"),
        ))
    }
}

/// So many keys lead to a world at most.
const DEEP: usize = 4;
/// So many parts of the state are looked at for each of them.
const WIDE: usize = 4096;

pub(super) fn world_at(game: &dyn AnyGame) -> Site {
    /// Look at what is just so many keys below `item`.
    fn look(item: &dyn Reflect, own: Option<&World>, at: &mut Vec<String>, depth: usize, left: &mut usize) -> bool {
        if let Some(any) = item.as_any() {
            let is_own = |world: &World| own.is_none_or(|own| std::ptr::eq(world, own));
            return depth == 0 && any.downcast_ref::<World>().is_some_and(is_own);
        }
        let mut found = false;
        if depth > 0 && item.part_kind() == Kind::Object {
            item.each_part(&mut |part| {
                if !found && *left > 0 {
                    *left -= 1;
                    at.push(part.key.to_owned());
                    found = look(part.item, own, at, depth - 1, left);
                    at.truncate(at.len() - usize::from(!found));
                }
            });
        }
        found
    }
    let own = game.world();
    // One level after the other. So a world near the top is found behind any map.
    for depth in 1..=DEEP {
        let (mut at, mut left) = (Vec::new(), WIDE);
        if look(game, own, &mut at, depth, &mut left) {
            return Site::At(at);
        }
        if left == 0 {
            return Site::Unknown;
        }
    }
    if own.is_some() { Site::Unknown } else { Site::Nowhere }
}

/// The variants of an enum.
pub(super) fn variants(shape: &Shape, shapes: &Shapes) -> Vec<&'static str> {
    match shape {
        Shape::Named(name) => match shapes.get(name).map(|shape| &shape.kind) {
            Some(TypeKind::Enum { variants }) => variants.iter().map(|variant| variant.name).collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// What a game consists of, by its types. So a component is known before an entity has it.
struct Look<'a> {
    base: &'a Base,
    state: Shape,
    shapes: Shapes,
    world: Option<&'a [String]>,
}

impl Look<'_> {
    /// Whether this path can lead to something that a save has. If only one of several types keeps the field for itself,
    /// that is a mistake too.
    fn path(&mut self, path: &str, write: bool) -> Result<()> {
        let mut unsaved = None;
        let right = self.way(path, write, &mut unsaved);
        unsaved.map_or(right, Err)
    }

    fn way(&mut self, path: &str, write: bool, unsaved: &mut Option<Fault>) -> Result<()> {
        check(path)?;
        let (keys, _) = split(path);
        let world =
            self.world.filter(|world| keys.len() > world.len() && keys.iter().zip(*world).all(|(key, own)| key == own));
        let Some(world) = world else {
            if write {
                is_part(path, self.world)?;
                let mut wrong = false;
                ends(&self.state, &self.shapes, &keys, &mut |shape, rest| {
                    // Nobody knows what a type without a description is.
                    let is_unknown = matches!(shape, Shape::Named(name) if self.shapes.get(name).is_none());
                    let ends = rest.is_empty() || is_unknown;
                    wrong |= ends && may_be_world(shape, &self.shapes, &mut BTreeSet::new());
                    !ends
                });
                if wrong {
                    let fault = Fault::new(format!("`{path}` can have a world in it, and the rights know only one"));
                    return Err(fault.fix("name the parts beside that world"));
                }
            }
            return below(&self.state, &self.shapes, &keys, unsaved);
        };
        let Some((name, rest)) = keys[world.len()..].get(1..).and_then(<[_]>::split_first) else {
            return if write { is_part(&keys.join("/"), self.world) } else { Ok(()) };
        };
        let types = &self.base.types;
        if ["id", "parent"].contains(name) {
            return if write && *name == "id" {
                Err(Fault::new("nobody can write the id of an entity").fix("write one of its components"))
            } else {
                below(&Shape::Any, &self.shapes, rest, unsaved)
            };
        }
        if name.contains('*') {
            let mut fault = Fault::new(format!("no component is like `{name}`")).fix(closest(name, types.names()));
            let mut is_there = false;
            for own in types.names().filter(|own| fits(name, own)) {
                let Some(shape) = types.shape(own, &mut self.shapes) else { continue };
                match below(&shape, &self.shapes, rest, unsaved) {
                    Ok(()) => is_there = true,
                    Err(other) => fault = other,
                }
            }
            return if is_there { Ok(()) } else { Err(fault) };
        }
        let Some(shape) = types.shape(name, &mut self.shapes) else {
            return Err(Fault::new(format!("there is no component `{name}`")).fix(closest(name, types.names())));
        };
        below(&shape, &self.shapes, rest, unsaved)
    }

    fn act(&mut self, right: &str) -> Result<()> {
        let (verb, name) = right.split_once(':').unwrap_or((right, ""));
        let all = || self.base.scenes.prefabs();
        match (verb, name) {
            ("play" | "tell", _) if !right.contains(':') => Ok(()),
            ("play" | "tell", _) => Err(Fault::new(format!("`{verb}` stands alone")).fix(format!("write `{verb}`"))),
            ("write" | "spawn" | "remove", "") => {
                let fix = format!("write `{verb}:` and what it is for");
                Err(Fault::new(format!("`{right}` does not say what it is for")).fix(fix))
            }
            ("write", path) => self.path(path, true),
            ("spawn", name) => {
                check(name)?;
                if all().any(|own| holds(name, own)) {
                    return Ok(());
                }
                Err(Fault::new(format!("there is no prefab `{name}`")).fix(closest(name, all())))
            }
            ("remove", name) => check(name),
            _ => Err(Fault::new(format!("there is no action `{verb}`")).fix(closest(verb, VERBS.into_iter()))),
        }
    }
}

/// Visit the shapes on the way of such a path, each with the keys that are left. The way ends where `visit` says so.
pub(super) fn ends(shape: &Shape, shapes: &Shapes, keys: &[&str], visit: &mut dyn FnMut(&Shape, &[&str]) -> bool) {
    if !visit(shape, keys) {
        return;
    }
    let Some((key, rest)) = keys.split_first() else { return };
    match shape {
        Shape::Optional(inner) => ends(inner, shapes, keys, visit),
        Shape::Map(inner) | Shape::List(inner) | Shape::Array(inner, _) => ends(inner, shapes, rest, visit),
        Shape::Tuple(all) => {
            let named = all.iter().enumerate().filter(|(at, _)| fits(key, &at.to_string()));
            named.for_each(|(_, inner)| ends(inner, shapes, rest, visit));
        }
        Shape::Record(_, all) => {
            all.iter().filter(|(name, _)| fits(key, name)).for_each(|(_, inner)| ends(inner, shapes, rest, visit));
        }
        Shape::Either(all) => all.iter().for_each(|inner| ends(inner, shapes, keys, visit)),
        Shape::Named(name) => match shapes.get(name).map(|shape| &shape.kind) {
            Some(TypeKind::Struct { fields, .. }) => {
                let named = fields.iter().filter(|field| fits(key, field.name));
                named.for_each(|field| ends(&field.shape, shapes, rest, visit));
            }
            Some(TypeKind::Enum { variants }) => {
                for variant in variants.iter().filter(|variant| fits(key, variant.name)) {
                    match (&variant.fields[..], variant.bare, rest.split_first()) {
                        ([only], true, _) => ends(&only.shape, shapes, rest, visit),
                        (fields, _, None) => fields.iter().for_each(|field| _ = visit(&field.shape, &[])),
                        (fields, _, Some((key, rest))) => {
                            let named = fields.iter().filter(|field| fits(key, field.name));
                            named.for_each(|field| ends(&field.shape, shapes, rest, visit));
                        }
                    }
                }
            }
            None => {}
        },
        _ => {}
    }
}

/// Visit the shapes of which this one consists.
pub(super) fn inside(shape: &Shape, shapes: &Shapes, visit: &mut dyn FnMut(&Shape)) {
    match shape {
        Shape::Map(inner) | Shape::Optional(inner) | Shape::List(inner) | Shape::Array(inner, _) => visit(inner),
        Shape::Tuple(all) | Shape::Either(all) => all.iter().for_each(visit),
        Shape::Record(_, all) => all.iter().for_each(|(_, inner)| visit(inner)),
        Shape::Named(name) => match shapes.get(name).map(|shape| &shape.kind) {
            Some(TypeKind::Struct { fields, .. }) => fields.iter().for_each(|field| visit(&field.shape)),
            Some(TypeKind::Enum { variants }) => {
                variants.iter().flat_map(|variant| &variant.fields).for_each(|field| visit(&field.shape));
            }
            None => {}
        },
        _ => {}
    }
}

/// Whether there can be a world in this, also one that is not there yet. It looks like any table without a known type.
pub(super) fn may_be_world(shape: &Shape, shapes: &Shapes, seen: &mut BTreeSet<String>) -> bool {
    match shape {
        Shape::Map(inner) if **inner == Shape::Any => return true,
        Shape::Named(name) if !seen.insert(name.clone()) => return false,
        // Nobody knows what that is.
        Shape::Named(name) if shapes.get(name).is_none() => return true,
        _ => {}
    }
    let mut found = false;
    inside(shape, shapes, &mut |inner| found = found || may_be_world(inner, shapes, seen));
    found
}

/// Whether a value of this shape can have such a part. A field that is named and that no save has comes into `unsaved`.
fn below(shape: &Shape, shapes: &Shapes, keys: &[&str], unsaved: &mut Option<Fault>) -> Result<()> {
    let Some((key, rest)) = keys.split_first() else { return Ok(()) };
    let mut among = |parts: Vec<(&str, &Shape)>| {
        let (mut fault, mut is_there) = (None, false);
        for (_, shape) in parts.iter().filter(|(name, _)| fits(key, name)) {
            match below(shape, shapes, rest, unsaved) {
                Ok(()) => is_there = true,
                Err(other) => fault = Some(other),
            }
        }
        if is_there {
            return Ok(());
        }
        let missing = || Fault::new(format!("there is no `{key}`")).fix(closest(key, parts.iter().map(|part| part.0)));
        Err(fault.unwrap_or_else(missing))
    };
    match shape {
        Shape::Any => Ok(()),
        Shape::Optional(inner) => below(inner, shapes, keys, unsaved),
        Shape::Map(inner) => below(inner, shapes, rest, unsaved),
        Shape::List(inner) | Shape::Array(inner, _) if key.contains('*') || key.parse::<usize>().is_ok() => {
            below(inner, shapes, rest, unsaved)
        }
        Shape::Tuple(inner) => {
            let names: Vec<_> = (0..inner.len()).map(|at| at.to_string()).collect();
            among(names.iter().map(String::as_str).zip(inner).collect())
        }
        Shape::Record(_, fields) => among(fields.iter().map(|(name, shape)| (*name, shape)).collect()),
        // Its parts are numbers, and only the type knows what they are called.
        Shape::Vector(..) if rest.is_empty() => Ok(()),
        Shape::Either(ways) if ways.iter().any(|way| below(way, shapes, keys, unsaved).is_ok()) => Ok(()),
        Shape::Named(name) => match shapes.get(name).map(|shape| &shape.kind) {
            None => Ok(()),
            Some(TypeKind::Struct { fields, .. }) => among_fields(fields, shapes, keys, unsaved),
            Some(TypeKind::Enum { variants }) => {
                let fits = variants.iter().filter(|variant| fits(key, variant.name));
                let mut fault = Fault::new(format!("there is no `{key}`"))
                    .fix(closest(key, variants.iter().map(|variant| variant.name)));
                let mut is_there = false;
                for variant in fits {
                    let part = match (&variant.fields[..], variant.bare, rest.split_first()) {
                        (_, _, None) => Ok(()),
                        ([only], true, _) => below(&only.shape, shapes, rest, unsaved),
                        (fields, ..) => among_fields(fields, shapes, rest, unsaved),
                    };
                    match part {
                        Ok(()) => is_there = true,
                        Err(other) => fault = other,
                    }
                }
                if is_there { Ok(()) } else { Err(fault) }
            }
        },
        _ => Err(Fault::new(format!("there is no `{key}` in a single value")).fix("end the path before it")),
    }
}

fn among_fields(fields: &[FieldShape], shapes: &Shapes, keys: &[&str], unsaved: &mut Option<Fault>) -> Result<()> {
    if let Some(field) = fields.iter().find(|field| field.transient && keys.first() == Some(&field.name)) {
        let fault = Fault::new(format!("`{}` is in no save, so a mod can neither see nor change it", field.name));
        return Err(unsaved.insert(fault.fix("name another part, or let the game save it")).clone());
    }
    let lasting = fields.iter().filter(|field| !field.transient);
    let fields = lasting.map(|field| (field.name, field.shape.clone())).collect();
    below(&Shape::Record("", fields), shapes, keys, unsaved)
}

/// Whether the game asks this with the type that `answers` in its settings says. Whoever writes a mod knows only that one.
#[cfg(not(feature = "packaged"))]
pub(crate) fn check_question<T: Reflect>(name: &str, kind: crate::any::GameKind) -> Option<Fault> {
    use std::any::{TypeId, type_name};
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashMap};
    thread_local! {
        /// The questions that are right, of each game and type.
        static RIGHT: RefCell<HashMap<(TypeId, &'static str), BTreeSet<String>>> = RefCell::default();
    }
    let key = (kind.id, type_name::<T>());
    if RIGHT.with_borrow(|all| all.get(&key).is_some_and(|names| names.contains(name))) {
        return None;
    }
    let mut shapes = Shapes::default();
    let own = T::describe(&mut shapes);
    let answers = crate::Settings::by(kind).mods.answers;
    let mut said =
        answers.iter().filter(|(right, _)| holds(right, name)).map(|(_, shape)| shape(&mut shapes)).peekable();
    let first = said.peek().map(Shape::text);
    let Some(first) = first.filter(|_| said.all(|shape| shape != own)) else {
        RIGHT.with_borrow_mut(|all| {
            let names = all.entry(key).or_default();
            // A name can have a number in it.
            if names.len() == 4096 {
                names.clear();
            }
            names.insert(name.to_owned());
        });
        return None;
    };
    let cause = format!("the game asks `{name}` with {}, and `answers` in `settings.mods` says {first}", own.text());
    Some(Fault::new(cause).fix(format!("write `(\"{name}\", <{}>::describe)` there", type_name::<T>())))
}
