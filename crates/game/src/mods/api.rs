//! `{"do": "api"}`: what a mod with code can read, change, send and answer in this game, with the type of each. It judges
//! the rights of a mod too, and names what was meant.
use super::Code;
use super::list::note;
use super::manifest::in_right;
use super::rights::{BODIES, Rights, about, check, component, covers, holds, may_be_world, split, variants, world_at};
use super::share::Share;
use super::tool::taken;
use crate::Mods;
use crate::any::AnyGame;
use crate::base::Base;
use agentengine_core::{Fault, Result, closest};
use agentengine_mods::{ABI, pack};
use agentengine_reflect::{FieldShape, Map, Shape, Shapes, TypeKind, Value, exact, fits, json};
use std::collections::BTreeSet;

#[cfg(all(test, not(feature = "packaged")))]
mod tests;

/// So many entities are named that have a component.
const SEEN: usize = 3;
/// A type can contain itself.
const DEEPEST: usize = 8;
/// So many faults of one mod are told.
const FAULTS: usize = 16;

/// With `"engine": false` the parts that every game has are left out. With `"mod": {"name", "text", "files"}`, the text of
/// its mod.toml and the names of its files, only those are there that it names, and `faults` has what is wrong with it.
pub(super) fn api(asked: &Value, base: &Base, game: &dyn AnyGame, allowed: Mods) -> Value {
    let mut api = Api::of(base, game, allowed);
    let mut faults = Vec::new();
    let mut only = (asked["engine"] == false).then(Vec::new);
    if let Some(own) = asked.get("mod") {
        let text = |key: &str| own[key].as_str().unwrap_or_default();
        let code = declared(text("name"), text("text"), base.kind.name, allowed);
        let code = code.map_err(|fault| faults.push(fault)).ok();
        let files = own["files"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let files: Vec<_> = files.map(str::to_owned).collect();
        faults.extend(code.iter().flat_map(|code| api.judge(code, &files)));
        let writes = |code: &Code| {
            code.does.iter().filter_map(|right| right.strip_prefix("write:").map(str::to_owned)).collect()
        };
        only = Some(code.map_or_else(Vec::new, |code| [writes(&code), code.reads].concat()));
    }
    if let Some(only) = only {
        api.found.retain(|one| !one.engine || only.iter().any(|own| leads(own, &one.path)));
    }
    let mut answer = api.told();
    if !faults.is_empty() {
        answer["faults"] = faults.into_iter().map(|fault| note(&in_manifest(fault))).collect();
    }
    answer
}

/// All that is wrong with what a mod asks for, each with the place. `files` are those of the mod, if the game runs
/// without it.
pub(super) fn judge(code: &Code, files: &[String], base: &Base, game: &dyn AnyGame, allowed: Mods) -> Vec<Fault> {
    Api::of(base, game, allowed).judge(code, files).into_iter().map(in_manifest).collect()
}

fn in_manifest(fault: Fault) -> Fault {
    Fault { file: "mod.toml".to_owned(), ..fault }
}

/// What the mod.toml of a mod says of its code, if this game would take it.
fn declared(name: &str, text: &str, game: &str, allowed: Mods) -> Result<Code> {
    let none = || Fault::new(format!("the mod `{name}` has no `[code]`"));
    taken(name, text, game, allowed)?.code.ok_or_else(|| {
        none().fix("only code needs src/api.rs. `agentengine mod new NAME --code` makes a mod with code")
    })
}

/// A value that a mod may read or write as a whole.
struct Found {
    path: String,
    field: FieldShape,
    /// What a mod asks for to read it: one of these.
    read: Vec<String>,
    write: Vec<String>,
    /// Some entities that have it at the first tick.
    seen: Vec<String>,
    engine: bool,
    /// What a mod can do with that beyond the path. Only a right that names it is for it.
    named: Option<&'static str>,
    /// To write it can bring bodies into play.
    counts: bool,
    /// It is heard, so to write it needs `play` too.
    heard: bool,
}

impl Found {
    fn new(path: String, field: FieldShape) -> Self {
        let (read, write, seen) = (Vec::new(), Vec::new(), Vec::new());
        Self { path, field, read, write, seen, engine: false, named: None, counts: false, heard: false }
    }
}

/// Something that is allowed, and what a mod asks for to have it here.
type Right = (&'static str, String);

/// Where a value stands.
#[derive(Clone, Default)]
struct At {
    seen: Vec<String>,
    engine: bool,
    depth: usize,
    /// The rights to read something around it as a whole. Whoever has that can look into it.
    held: Vec<Right>,
}

/// What a mod can read, change, send and answer here, and nothing that the game does not allow.
struct Api<'a> {
    base: &'a Base,
    game: &'a dyn AnyGame,
    allowed: Mods,
    world: Option<Vec<String>>,
    /// It has no rights. It knows what the engine says of others.
    table: Rights,
    reads: Vec<&'static str>,
    writes: Vec<&'static str>,
    command: Shape,
    shapes: Shapes,
    found: Vec<Found>,
    /// The rights that stand for something in `found`.
    used: BTreeSet<(&'static str, &'static str)>,
}

impl<'a> Api<'a> {
    fn of(base: &'a Base, game: &'a dyn AnyGame, allowed: Mods) -> Self {
        let mut shapes = Shapes::default();
        let command = (base.kind.commands)(&mut shapes);
        let state = (base.kind.shape)(&mut shapes);
        let known = |right: &&str| right.chars().all(in_right);
        let mut api = Self {
            base,
            game,
            allowed,
            world: world_at(game).keys().map(<[_]>::to_vec),
            table: Rights::none(base),
            reads: allowed.reads.iter().copied().filter(known).collect(),
            writes: allowed.does.iter().filter_map(|right| right.strip_prefix("write:")).filter(known).collect(),
            command,
            shapes,
            found: Vec::new(),
            used: BTreeSet::new(),
        };
        for field in fields(&state, &api.shapes) {
            api.walk(field.name.to_owned(), &field, &At::default());
        }
        let adds = allowed.does.iter().any(|right| right.starts_with("spawn:"));
        if adds || api.found.iter().any(|one| one.counts) {
            let about = "How many more bodies it can bring into play.";
            let field = FieldShape { max: Some(allowed.bodies as f64), ..plain(about, Shape::Whole("u32")) };
            let read = vec![BODIES.to_owned()];
            api.found.push(Found { read, engine: true, ..Found::new(BODIES.to_owned(), field) });
        }
        api
    }

    /// Whether the game lets a mod play sounds.
    fn plays(&self) -> bool {
        self.allowed.does.contains(&"play")
    }

    fn is_open(&self, path: &str) -> bool {
        self.reads.iter().chain(&self.writes).any(|own| leads(own, path))
    }

    /// Everything open from `path` on. What has fields is told by them.
    fn walk(&mut self, path: String, field: &FieldShape, at: &At) {
        if field.transient || at.depth > DEEPEST || at.held.is_empty() && !self.is_open(&path) {
            return;
        }
        let world = self.world.as_deref();
        let (mut read, mut write) = (rights(&self.reads, &path), rights(&self.writes, &path));
        write.retain(|(own, path)| self.table.gives(path, own, world));
        if self.table.check_use(&format!("write:{path}"), self.plays(), world).is_err() {
            write.clear();
        }
        let row = component(&path, world).and_then(|name| self.table.known.row(name));
        let is_beside = !world.is_some_and(|world| path.starts_with(&format!("{}/", world.join("/"))));
        if is_beside && may_be_world(&field.shape, &self.shapes, &mut BTreeSet::new()) {
            write.clear();
        }
        let mut below = At { depth: at.depth + 1, ..at.clone() };
        below.held.extend(read.iter().filter(|one| is_whole(one)).cloned());
        if world.is_some_and(|world| world.join("/") == path) {
            return self.components(&path, below);
        }
        let before = self.found.len();
        for part in fields(&field.shape, &self.shapes) {
            self.walk(format!("{path}/{}", part.name), &part, &below);
        }
        if self.found.len() > before {
            // Its parts say all but this.
            write.retain(is_whole);
            read.retain(|one| is_whole(one) && !write.is_empty());
        } else {
            read.extend(at.held.iter().cloned());
        }
        // Some rights are for the parts of a list alone.
        let long = path.split('/').count();
        let goes_on = |own: &&str| split(own).0.len() > long && leads(own, &path);
        let inside = self.reads.iter().chain(&self.writes).any(goes_on).then(|| format!("{path}/*"));
        if !read.is_empty() || !write.is_empty() {
            let used = |list, all: &[Right]| all.iter().map(|(own, _)| (list, *own)).collect::<Vec<_>>();
            self.used.extend([used("reads", &read), used("does", &write)].concat());
            let mut field = field.clone();
            limit(&mut field);
            let row = row.filter(|_| !write.is_empty());
            let named = self.table.known.says(&path, false).filter(|_| !write.is_empty());
            let (counts, heard) = row.map_or((false, false), |row| (row.counts, row.heard));
            let (seen, engine) = (at.seen.clone(), at.engine);
            let (read, write) = (widest(read), widest(write));
            self.found.push(Found { read, write, seen, engine, named, counts, heard, ..Found::new(path, field) });
        }
        if let (Some(path), Shape::Map(item) | Shape::List(item) | Shape::Array(item, _)) = (inside, bare(&field.shape))
        {
            self.walk(path, &plain("", (**item).clone()), &below);
        }
    }

    fn components(&mut self, world: &str, mut at: At) {
        let (base, game) = (self.base, self.game);
        let of_engine = base.engine_types();
        at.held.extend(rights(&self.reads, &format!("{world}/*")).into_iter().filter(is_whole));
        let mut parent = plain("The entity on which it hangs, by its name.", Shape::Text);
        parent.name = "parent";
        self.walk(format!("{world}/*/parent"), &parent, &at);
        for name in base.types.names() {
            let path = format!("{world}/*/{name}");
            if at.held.is_empty() && !self.is_open(&path) {
                continue;
            }
            let Some(shape) = base.types.shape(name, &mut self.shapes) else { continue };
            let mut seen = Vec::new();
            if let Some(world) = game.world() {
                world.each_named(name, &mut |one, _| {
                    let label = world.label(one);
                    if seen.len() < SEEN && self.is_open(&path.replacen('*', &label, 1)) {
                        seen.push(label);
                    }
                });
            }
            let engine = of_engine.agree(&base.types, name);
            self.walk(path, &plain(base.types.about(name), shape), &At { seen, engine, ..at.clone() });
        }
    }

    fn told(self) -> Value {
        let plays = self.plays();
        let Self { base, game, allowed, command, mut shapes, found, used, world, table, .. } = self;
        let asked: Vec<_> =
            allowed.answers.iter().map(|(name, shape)| (*name, plain("", shape(&mut shapes)))).collect();
        let types = types(&shapes);
        let mut others = Vec::new();
        let mut other =
            |list: &str, right: &str, why: String| others.push(json!({"in": list, "right": right, "why": why}));

        let mut paths = Map::new();
        for one in found {
            let mut entry = json!({"schema": shapes.field_schema(&one.field)});
            for (key, list) in [("read", one.read), ("write", one.write), ("seen", one.seen)] {
                if !list.is_empty() {
                    entry[key] = list.into();
                }
            }
            for (key, is_so) in [("engine", one.engine), ("body", one.counts), ("play", one.heard)] {
                if is_so {
                    entry[key] = true.into();
                }
            }
            if let Some(says) = one.named {
                entry["named"] = says.into();
            }
            paths.insert(one.path, entry);
        }
        let odd = |right: &str| {
            (!right.chars().all(in_right))
                .then(|| format!("no mod can ask for it: the game has to write `{}`", askable(right)))
        };
        for right in allowed.reads.iter().filter(|right| !used.contains(&("reads", **right))) {
            let why = odd(right).or_else(|| missing(&only("reads", right), &allowed, game, base));
            other(
                "reads",
                right,
                why.unwrap_or_else(|| format!("a part without a name of its own: `game.get(\"{right}\")`")),
            );
        }
        let commands = commands(&command, &shapes, &types, allowed.sends);
        let names = variants(&command, &shapes);
        for right in allowed.sends {
            let own = exact(&names, right).unwrap_or(right);
            if !names.iter().any(|name| fits(own, name)) && !(names.is_empty() && own == "*") {
                other("sends", right, "the game has no such command".into());
            }
        }
        let mut prefabs = Map::new();
        for right in allowed.does {
            let (verb, own) = right.split_once(':').unwrap_or((right, ""));
            let why = match verb {
                _ if odd(right).is_some() => odd(right).unwrap_or_default(),
                "write" if used.contains(&("does", own)) => continue,
                "write" => missing(&only("does", right), &allowed, game, base)
                    .or_else(|| Some(table.check_use(right, plays, world.as_deref()).err()?.cause))
                    .unwrap_or_else(|| format!("a part without a name of its own: `act.write(\"{own}\", value)`")),
                "spawn" => {
                    let names: Vec<_> = base.scenes.prefabs().filter(|name| holds(own, name)).collect();
                    let one = |name: &&str| ((*name).to_owned(), json!({"right": format!("spawn:{}", askable(name))}));
                    prefabs.extend(names.iter().map(one));
                    if !names.is_empty() {
                        continue;
                    }
                    "there is no such prefab".into()
                }
                "remove" => "`act.remove(name)`".into(),
                "play" => "`act.play(sound, at)`".into(),
                "tell" => "`act.tell(text)`".into(),
                _ => "nothing that a mod can do".into(),
            };
            other("does", right, why);
        }
        let answers: Vec<_> = asked.iter().map(|(name, _)| *name).collect();
        let questions: Map<String, Value> =
            asked.iter().map(|(name, field)| ((*name).to_owned(), shapes.field_schema(field))).collect();
        for name in answers.iter().filter(|name| name.contains('*')) {
            other("answers", name, "the name that the game asks with stands in `question` of `answer`".into());
        }
        // One that is alone. More of them share that.
        let share = Share::of(1);
        let mut answer = json!({
            "abi": ABI, "game": base.kind.name, "version": allowed.version,
            "files": allowed.files, "code": allowed.code, "world": world_at(game).keys().map(|keys| keys.join("/")),
            "reads": allowed.reads, "sends": allowed.sends, "does": allowed.does, "answers": answers,
            "commands": commands, "paths": paths, "prefabs": prefabs, "questions": questions, "others": others,
            "limits": {"fuel": share.limits.fuel, "memory": share.limits.memory, "parts": share.parts,
                "bytes": share.bytes, "bodies": allowed.bodies, "kept": pack::MAX_KEEP},
        });
        let mut used = Map::new();
        mentioned(&answer, &types, &mut used);
        answer["$defs"] = used.into();
        answer
    }

    /// What is wrong with the rights that a mod asks for, also with those from which nothing can come. A game can have names
    /// that it does not allow, so what was meant is only looked for among those that it does. `files` can bring prefabs.
    fn judge(&self, code: &Code, files: &[String]) -> Vec<Fault> {
        if let Err(fault) = world_at(self.game).check() {
            return vec![fault];
        }
        let is_wrong = |code: &Code| Rights::new(code, &self.allowed, self.game, self.base).err();
        let world = self.world.as_deref();
        // A mod can have such a right, and then each write is refused.
        let plays = code.does.iter().any(|right| right == "play");
        let is_vain = |right: &String| self.table.check_use(right, plays, world).err();
        if is_wrong(code).is_none() && !code.does.iter().any(|right| is_vain(right).is_some()) {
            return Vec::new();
        }
        let commands = variants(&self.command, &self.shapes);
        let may = |name: &str| self.allowed.sends.iter().any(|own| fits(exact(&commands, own).unwrap_or(own), name));
        let known = |list: &str| -> Vec<String> {
            let found = |rights: fn(&Found) -> &Vec<String>| self.found.iter().flat_map(rights).cloned();
            let own = |all: &'static [&'static str]| all.iter().map(|right| (*right).to_owned());
            match list {
                "reads" => found(|one| &one.read).chain(own(self.allowed.reads)).collect(),
                "sends" => commands.iter().filter(|name| may(name)).map(|name| (*name).to_owned()).collect(),
                "does" => {
                    let prefabs = self.base.scenes.prefabs().map(|name| format!("spawn:{}", askable(name)));
                    let prefabs = prefabs.filter(|right| self.allowed.does.iter().any(|own| covers(own, right)));
                    let writes = found(|one| &one.write).map(|path| format!("write:{path}"));
                    writes.chain(prefabs).chain(own(self.allowed.does)).collect()
                }
                _ => self.allowed.answers.iter().map(|(name, _)| (*name).to_owned()).collect(),
            }
        };
        let prefab = |file: &String| {
            let name = file.strip_prefix("prefabs/")?.strip_suffix(".toml")?;
            (!name.ends_with(".add")).then(|| name.to_owned())
        };
        let brings: Vec<_> = files.iter().filter_map(prefab).collect();
        let is_brought =
            |right: &str| right.strip_prefix("spawn:").is_some_and(|own| brings.iter().any(|name| holds(own, name)));
        let fault = |(list, right, alone): (&str, &String, Code)| {
            // The game does not know that prefab yet, and says so.
            let wrong = if is_brought(right) {
                let is_let = self.allowed.does.iter().any(|own| covers(own, right));
                (!is_let).then(|| about(list, Fault::new(format!("this game lets no mod do `{right}`"))))
            } else {
                is_wrong(&alone).and_then(|all| all.into_iter().next())
            };
            let Some(fault) = wrong else { return is_vain(right).map(|fault| about(list, fault)) };
            // The engine says best what to do about its own types.
            let table = self.table.check_table(right, &self.allowed, world).err();
            let is_of_table = list == "does" && table.is_some_and(|table| fault.cause.ends_with(&table.cause));
            if is_of_table || check(right).is_err() {
                return Some(fault);
            }
            let near = closest(right, known(list).iter().map(String::as_str));
            let none = "nothing that this game allows is like it. `agentengine mod api` lists what there is";
            Some(fault.fix(if near.starts_with("did you mean") { near.as_str() } else { none }))
        };
        each(code).filter_map(fault).take(FAULTS).collect()
    }
}

/// Each right of a mod: its list in `[code]`, the right, and code that asks for nothing else.
pub(super) fn each(code: &Code) -> impl Iterator<Item = (&'static str, &String, Code)> {
    let lists = [("reads", &code.reads), ("sends", &code.sends), ("does", &code.does), ("answers", &code.answers)];
    lists.into_iter().flat_map(|(list, rights)| rights.iter().map(move |right| (list, right, only(list, right))))
}

/// Code that asks for this right in this list, and for nothing else.
fn only(list: &str, right: &str) -> Code {
    let own = |name: &str| if name == list { vec![right.to_owned()] } else { Vec::new() };
    let [reads, sends, does, answers] = ["reads", "sends", "does", "answers"].map(own);
    Code { file: String::new(), reads, sends, does, answers, every: 1 }
}

/// Why nothing stands for this right of the game itself.
fn missing(code: &Code, allowed: &Mods, game: &dyn AnyGame, base: &Base) -> Option<String> {
    let fault = Rights::new(code, allowed, game, base).err()?.into_iter().next()?;
    Some(fault.cause.split_once(": ").map_or(fault.cause.clone(), |(_, cause)| cause.to_owned()))
}

/// A name as a mod can write it into its mod.toml.
fn askable(name: &str) -> String {
    let mut right = String::new();
    for c in name.chars() {
        if in_right(c) {
            right.push(c);
        } else if !right.ends_with('*') {
            right.push('*');
        }
    }
    right
}

fn rights(all: &[&'static str], path: &str) -> Vec<Right> {
    all.iter().filter_map(|own| Some((*own, narrow(own, path)?))).collect()
}

/// Whether it is for this value alone, and not for each of its parts.
fn is_whole((own, _): &Right) -> bool {
    !split(own).1
}

/// Without those that another one has in it.
fn widest(rights: Vec<Right>) -> Vec<String> {
    let all: BTreeSet<String> = rights.into_iter().map(|(_, right)| right).collect();
    all.iter().filter(|one| !all.iter().any(|other| other != *one && covers(other, one))).cloned().collect()
}

/// The numbers that have place in a small type.
fn limit(field: &mut FieldShape) {
    let (least, most) = match bare(&field.shape) {
        Shape::Whole("u8") => (0., 255.),
        Shape::Whole("u16") => (0., 65_535.),
        Shape::Whole("i8") => (-128., 127.),
        Shape::Whole("i16") => (-32_768., 32_767.),
        _ => return,
    };
    (field.min, field.max) = (Some(field.min.unwrap_or(least)), Some(field.max.unwrap_or(most)));
}

/// What is there if there is something.
fn bare(shape: &Shape) -> &Shape {
    match shape {
        Shape::Optional(inner) => bare(inner),
        _ => shape,
    }
}

fn plain(doc: &'static str, shape: Shape) -> FieldShape {
    FieldShape { name: "", doc, shape, default: None, min: None, max: None, transient: false, added: false }
}

/// The fields of a type that has names for them.
fn fields(shape: &Shape, shapes: &Shapes) -> Vec<FieldShape> {
    let Shape::Named(name) = bare(shape) else { return Vec::new() };
    match shapes.get(name).map(|shape| &shape.kind) {
        Some(TypeKind::Struct { list: false, fields }) => fields.clone(),
        _ => Vec::new(),
    }
}

/// Whether this right is for something at the path, above or below it. `*` in the path stands for any key.
fn leads(right: &str, path: &str) -> bool {
    split(right).0.iter().zip(path.split('/')).all(|(own, key)| key == "*" || fits(own, key))
}

/// What a mod asks for to have all of `path`. That is the path, or a part of it if the game allows no more.
fn narrow(right: &str, path: &str) -> Option<String> {
    let ((own, deep), keys) = (split(right), path.split('/').collect::<Vec<_>>());
    if own.len() > keys.len() || own.len() < keys.len() && !deep {
        return None;
    }
    let key = |(at, key): (usize, &&str)| match own.get(at) {
        Some(own) if *key == "*" => Some((*own).to_owned()),
        Some(own) => fits(own, key).then(|| (*key).to_owned()),
        None => Some((*key).to_owned()),
    };
    Some(keys.iter().enumerate().map(key).collect::<Option<Vec<_>>>()?.join("/"))
}

/// All types as schemas, without the fields that no mod sees.
fn types(shapes: &Shapes) -> Map<String, Value> {
    let Value::Object(mut all) = shapes.json_schema(&Shape::Any)["$defs"].take() else { return Map::new() };
    for shape in shapes.types() {
        let TypeKind::Struct { fields, .. } = &shape.kind else { continue };
        let Some(schema) = all.get_mut(&shape.name) else { continue };
        // A type that a text can stand for has two ways.
        let schema = if schema["anyOf"].is_array() { &mut schema["anyOf"][1] } else { schema };
        for field in fields.iter().filter(|field| field.transient) {
            schema["properties"].as_object_mut().map(|own| own.shift_remove(field.name));
        }
    }
    all
}

/// Of the types only those that somebody refers to.
fn mentioned(value: &Value, types: &Map<String, Value>, used: &mut Map<String, Value>) {
    match value {
        Value::Object(map) => {
            let name = map.get("$ref").and_then(|name| name.as_str()?.strip_prefix("#/$defs/"));
            if let Some((name, own)) = name.and_then(|name| types.get_key_value(name))
                && !used.contains_key(name)
            {
                used.insert(name.clone(), own.clone());
                mentioned(own, types, used);
            }
            map.values().for_each(|value| mentioned(value, types, used));
        }
        Value::Array(items) => items.iter().for_each(|value| mentioned(value, types, used)),
        _ => {}
    }
}

/// The commands that a mod may send, with what each takes.
fn commands(command: &Shape, shapes: &Shapes, types: &Map<String, Value>, sends: &[&str]) -> Map<String, Value> {
    let named = match command {
        Shape::Named(name) => shapes.get(name).zip(types.get(name)).map(|(shape, own)| (&shape.kind, &own["oneOf"])),
        _ => None,
    };
    let Some((TypeKind::Enum { variants }, schemas)) = named else {
        let takes = || ("*".to_owned(), json!({"takes": shapes.field_schema(&plain("", command.clone()))}));
        return sends.contains(&"*").then(takes).into_iter().collect();
    };
    let variants = variants.iter().zip(schemas.as_array().into_iter().flatten());
    let names: Vec<_> = variants.clone().map(|(variant, _)| variant.name).collect();
    let may = |name: &str| sends.iter().any(|own| fits(exact(&names, own).unwrap_or(own), name));
    let one = |schema: &Value, name: &str, doc: &str| {
        let mut entry = Map::new();
        entry.extend((!doc.is_empty()).then(|| ("about".to_owned(), doc.into())));
        entry.extend(schema["properties"].get(name).map(|takes| ("takes".to_owned(), takes.clone())));
        Value::Object(entry)
    };
    variants
        .filter(|(variant, _)| may(variant.name))
        .map(|(variant, schema)| (variant.name.to_owned(), one(schema, variant.name, variant.doc)))
        .collect()
}
