//! `api.rs` of a mod: a function for each thing that its game lets it read and do, made from what the game says of
//! itself. The mod needs no crate for it but `agentengine-mod`.
//!
//! The game can be the program of a stranger. So its texts come into the code in two ways and in no other: as a comment
//! by [`Code::note`], and as a text of Rust by [`literal`]. All names go through [`ident`].
use crate::mods::plain;
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::fmt::Write;

/// How each such file begins. One that does not is of somebody else.
pub const FIRST: &str = "// Made by `agentengine mod api`";
/// Longer descriptions of a value are cut.
const WORDS: usize = 160;

const HELPER: &str = r"
fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
    value.as_array()?.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?.try_into().ok()
}
";

const KEYWORDS: &str = " abstract as async at await become box break const continue crate do dyn else enum extern false \
                        final fn for gen if impl in let loop macro match mod move mut numbers override priv pub ref \
                        return self static struct super trait true try type typeof unsafe unsized use virtual where \
                        while yield ";

/// What a value is in Rust. All numbers have 64 bits, so that none loses digits.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Bool,
    Natural,
    Whole,
    Number,
    Text,
    Numbers(u64),
    Other,
}

impl Kind {
    /// And whether there can be nothing.
    fn of(schema: &Value, types: &Value) -> (Self, bool) {
        let (schema, optional) = resolved(schema, types);
        let least = &schema["minItems"];
        let kind = match schema["type"].as_str() {
            Some("boolean") => Self::Bool,
            Some("integer") if schema["minimum"].as_f64().is_some_and(|least| least >= 0.) => Self::Natural,
            Some("integer") => Self::Whole,
            Some("number") => Self::Number,
            Some("string") => Self::Text,
            Some("array") if schema["items"]["type"] == "number" && least == &schema["maxItems"] => {
                least.as_u64().filter(|count| *count > 0).map_or(Self::Other, Self::Numbers)
            }
            None if choices(schema).is_some() => Self::Text,
            _ => Self::Other,
        };
        (kind, optional)
    }
    /// The type that is read, and how it comes out of `value`. One with `&'a` lives as long as the game.
    fn read(self) -> (String, &'static str) {
        let (kind, how) = match self {
            Self::Bool => ("bool", ".and_then(Value::as_bool)"),
            Self::Natural => ("u64", ".and_then(Value::as_u64)"),
            Self::Whole => ("i64", ".and_then(Value::as_i64)"),
            Self::Number => ("f64", ".and_then(Value::as_f64)"),
            Self::Text => ("&'a str", ".and_then(Value::as_str)"),
            Self::Numbers(count) => return (format!("[f64; {count}]"), ".and_then(numbers)"),
            Self::Other => ("&'a Value", ""),
        };
        (kind.into(), how)
    }
    fn written((kind, optional): (Self, bool)) -> String {
        let own = kind.read().0.replace("&'a ", "&");
        match (kind, optional) {
            (Self::Other, _) => "Value".into(),
            (_, true) => format!("Option<{own}>"),
            _ => own,
        }
    }
}

/// What a schema stands for, and whether there can be nothing.
fn resolved<'a>(schema: &'a Value, types: &'a Value) -> (&'a Value, bool) {
    let name = schema["$ref"].as_str().and_then(|name| name.strip_prefix("#/$defs/"));
    let own = name.and_then(|name| types.get(name)).unwrap_or(schema);
    match own["anyOf"].as_array().map(Vec::as_slice) {
        Some([inner, nothing]) if nothing["type"] == "null" && inner["anyOf"].is_null() => {
            (resolved(inner, types).0, true)
        }
        _ => (own, false),
    }
}

/// The names of an enum that has nothing else.
fn choices(schema: &Value) -> Option<Vec<&str>> {
    let names = schema["oneOf"].as_array()?.iter().map(|one| one["const"].as_str());
    names.collect::<Option<Vec<_>>>().filter(|names| !names.is_empty())
}

/// What a value can be, for people.
pub fn words(schema: &Value, types: &Value) -> String {
    let (own, optional) = resolved(schema, types);
    let limit = |key: &str| schema[key].as_f64().or(own[key].as_f64());
    let limits = match (limit("minimum"), limit("maximum")) {
        (Some(a), Some(b)) => format!(" from {a} to {b}"),
        (Some(a), None) => format!(" from {a}"),
        (None, Some(b)) => format!(" up to {b}"),
        (None, None) => String::new(),
    };
    let mut text = match Kind::of(schema, types).0 {
        Kind::Bool => "true or false".into(),
        Kind::Natural | Kind::Whole => format!("a whole number{limits}"),
        Kind::Number => format!("a number{limits}"),
        Kind::Text => choices(own).map_or("a text".into(), |names| format!("one of `{}`", names.join("`, `"))),
        Kind::Numbers(count) => format!("{count} numbers"),
        Kind::Other => match own["properties"].as_object().filter(|parts| !parts.is_empty()) {
            Some(parts) => format!("an object with `{}`", parts.keys().cloned().collect::<Vec<_>>().join("`, `")),
            None if own.as_object().is_none_or(Map::is_empty) => "any value".into(),
            None => format!("JSON such as {own}"),
        },
    };
    if let Some((end, _)) = text.char_indices().nth(WORDS) {
        text.truncate(end);
        text += " ..";
    }
    if optional { text + ", or nothing" } else { text }
}

/// What comes of a write beyond the value, and what it needs for that.
pub fn beyond(one: &Value) -> String {
    let named = one["named"].as_str().map(|says| format!("{}. Only a right that names it is enough.", plain(says)));
    let body = (one["body"] == true).then(|| "It can bring bodies into play, and they have a limit.".to_owned());
    let play = (one["play"] == true).then(|| "It is heard, so it needs `play` too.".to_owned());
    [named, body, play].into_iter().flatten().collect::<Vec<_>>().join(" ")
}

/// A text of somebody else as Rust writes it.
fn literal(text: &str) -> String {
    format!("{text:?}")
}

/// Code of Rust that is being written.
#[derive(Default)]
struct Code(String);

impl Code {
    /// A comment, each line of it with this mark.
    fn note(&mut self, mark: &str, text: &str) {
        for line in text.lines() {
            let _ = writeln!(self.0, "{}", format!("{mark} {}", plain(line)).trim_end());
        }
    }
    /// The comment of a function, with what `[code]` needs for it: one of these rights.
    fn docs(&mut self, about: &str, list: &str, rights: &[String]) {
        self.0.push('\n');
        self.note("///", about);
        let rights: Vec<_> = rights.iter().map(|right| format!("`{list} = [{}]`", literal(right))).collect();
        self.0.push_str("///\n");
        self.note("///", &format!("Needs {} in `[code]` of mod.toml.", rights.join(" or ")));
    }
}

/// The whole file.
pub fn code(api: &Value) -> String {
    let types = &api["$defs"];
    let text = |value: &Value| plain(value.as_str().unwrap_or_default());
    let mut out = Code::default();
    let game = format!("{} {}", text(&api["game"]), text(&api["version"]));
    out.note(
        "//",
        &format!(
            "{} from what {} says of itself. Do not edit: the next call replaces it.",
            &FIRST[3..],
            game.trim_end()
        ),
    );
    let limit = |key: &str| api["limits"][key].as_u64().unwrap_or_default();
    let (fuel, parts, bytes, kept) = (limit("fuel"), limit("parts"), limit("bytes") >> 10, limit("kept") >> 10);
    out.note(
        "//",
        &format!(
            "In a tick a mod alone has {fuel} units of fuel, looks at {parts} parts of the state and reads {bytes} KB. \
             More mods with code share that. Each keeps at most {kept} KB."
        ),
    );
    out.note("//", "Of the parts that every game has only those are here that `[code]` of mod.toml names.");
    out.0.push_str("#![allow(dead_code, unused_imports)]\nuse agentengine_mod::{Acts, Game, Value, json};\n");
    out.0.push_str(HELPER);
    let mut names = BTreeSet::new();
    let entries = |key: &str| api[key].as_object().into_iter().flatten();
    let texts = |value: &Value| -> Vec<String> {
        value.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    };
    for (path, one) in entries("paths") {
        let inside = api["world"].as_str().and_then(|world| path.strip_prefix(world)?.strip_prefix("/*/"));
        let (named, place, given) = place(path, inside.is_some());
        let name = ident(inside.unwrap_or(&named));
        let kind = Kind::of(&one["schema"], types);
        let mut about = about(&one["schema"], types);
        let seen = texts(&one["seen"]);
        if !seen.is_empty() {
            let _ = write!(about, "\nAt the start `{}` has it.", seen.join("`, `").replace(['\n', '\r'], " "));
        }
        let (read, write) = (texts(&one["read"]), texts(&one["write"]));
        if !read.is_empty() {
            out.docs(&about, "reads", &read);
            let (kind, how) = kind.0.read();
            let life = if kind.contains("'a") { ("<'a>", "&'a ") } else { ("", "&") };
            let name = unique(&mut names, name.clone());
            let given = given.iter().map(|one| format!(", {one}: &str")).collect::<String>();
            let _ = writeln!(
                out.0,
                "pub fn {name}{}(game: {}Game{given}) -> Option<{kind}> {{\n    game.get({place}){how}\n}}",
                life.0, life.1
            );
        }
        if !write.is_empty() {
            let about = format!("{about}\n{}", beyond(one));
            out.docs(about.trim_end(), "does", &write.iter().map(|right| format!("write:{right}")).collect::<Vec<_>>());
            let name = unique(&mut names, format!("set_{name}"));
            let given = given.iter().map(|one| format!("{one}: &str, ")).collect::<String>();
            let _ = writeln!(
                out.0,
                "pub fn {name}(act: &mut Acts, {given}value: {}) {{\n    act.write({place}, value);\n}}",
                Kind::written(kind)
            );
        }
    }
    for (command, one) in entries("commands") {
        let takes = one.get("takes");
        let said = one["about"].as_str().unwrap_or_default().to_owned();
        out.docs(
            &takes.map_or(said.clone(), |takes| format!("{said}\n{}", about(takes, types)).trim_start().into()),
            "sends",
            std::slice::from_ref(command),
        );
        // The commands of some games have no names.
        let own = if command == "*" { "send".into() } else { format!("send_{}", ident(command)) };
        let (name, own) = (unique(&mut names, own), literal(command));
        let _ = match takes {
            Some(takes) => {
                let kind = Kind::written(Kind::of(takes, types));
                let value = if command == "*" { "value".into() } else { format!("json!({{{own}: value}})") };
                writeln!(out.0, "pub fn {name}(act: &mut Acts, value: {kind}) {{\n    act.send({value});\n}}")
            }
            None => writeln!(out.0, "pub fn {name}(act: &mut Acts) {{\n    act.send({own});\n}}"),
        };
    }
    for (prefab, one) in entries("prefabs") {
        let right = one["right"].as_str().unwrap_or_default().to_owned();
        out.docs("The entity gets the name of the mod in front, such as `mod:name`.", "does", &[right]);
        let name = unique(&mut names, format!("spawn_{}", ident(prefab)));
        let _ = writeln!(
            out.0,
            "pub fn {name}(act: &mut Acts, name: &str, at: [f64; 3]) {{\n    let [x, y, z] = at.map(|x| x as f32);\n    \
             act.spawn({}, name, agentengine_mod::vec3(x, y, z));\n}}",
            literal(prefab)
        );
    }
    for (question, schema) in entries("questions").filter(|(question, _)| !question.contains('*')) {
        let about = format!("A question of the game, for `answer`.\n{}", about(schema, types));
        out.docs(&about, "answers", std::slice::from_ref(question));
        let name = unique(&mut names, ident(question).to_uppercase());
        let _ = writeln!(out.0, "pub const {name}: &str = {};", literal(question));
    }
    let others: Vec<_> = api["others"].as_array().into_iter().flatten().collect();
    if !others.is_empty() {
        out.0.push('\n');
        out.note("//", "What the game allows too, without a function here:");
    }
    for one in others {
        let right = literal(one["right"].as_str().unwrap_or_default());
        out.note("//", &format!("`{} = [{right}]`: {}", text(&one["in"]), text(&one["why"])));
    }
    out.0
}

/// The comment of a value and what it can be.
fn about(schema: &Value, types: &Value) -> String {
    let words = words(schema, types).replace(['\n', '\r'], " ");
    let words = words[..1].to_uppercase() + &words[1..] + ".";
    schema["description"].as_str().map_or(words.clone(), |about| format!("{about}\n{words}"))
}

/// A path without its stars, as an expression of Rust, and the names of what stands for the stars.
fn place(path: &str, in_world: bool) -> (String, String, Vec<String>) {
    let (mut named, mut keys, mut given) = (Vec::new(), Vec::new(), Vec::new());
    for key in path.split('/') {
        if key == "*" {
            let name = match given.len() {
                0 if in_world => "entity".to_owned(),
                0 => "key".into(),
                more => format!("key_{}", more + 1),
            };
            keys.push(format!("{{{name}}}"));
            given.push(name);
        } else {
            named.push(key);
            keys.push(key.replace('{', "{{").replace('}', "}}"));
        }
    }
    let place = if given.is_empty() { literal(path) } else { format!("&format!({})", literal(&keys.join("/"))) };
    (named.join("/"), place, given)
}

/// A name of Rust: `lamp/onFire` is `lamp_on_fire`.
fn ident(text: &str) -> String {
    let mut out = String::new();
    let mut before = '_';
    for c in text.chars().filter(|c| *c != '*') {
        let plain = c.is_ascii_alphanumeric();
        let begins = c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit());
        if (begins || !plain) && !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
        out.extend(plain.then(|| c.to_ascii_lowercase()));
        before = c;
    }
    let out = out.trim_end_matches('_');
    match out {
        "" => "all".into(),
        _ if out.starts_with(|c: char| c.is_ascii_digit()) => format!("n{out}"),
        _ if KEYWORDS.contains(&format!(" {out} ")) => format!("{out}_"),
        _ => out.into(),
    }
}

fn unique(names: &mut BTreeSet<String>, name: String) -> String {
    let more = (2..).map(|n| format!("{name}_{n}"));
    let name = std::iter::once(name.clone()).chain(more).find(|name| !names.contains(name)).unwrap_or(name);
    names.insert(name.clone());
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_are_names_of_rust_and_each_is_there_once() {
        for (text, name) in [
            ("lamp/onFire", "lamp_on_fire"),
            ("trees/old-oak", "trees_old_oak"),
            ("HTTPServer2Go", "httpserver2_go"),
            ("type", "type_"),
            ("2d", "n2d"),
            ("Übel", "bel"),
            ("*", "all"),
        ] {
            assert_eq!(ident(text), name, "{text}");
        }
        let mut names = BTreeSet::new();
        let all = ["a", "a", "a_2", "a"].map(|name| unique(&mut names, name.into()));
        assert_eq!(all, ["a", "a_2", "a_2_2", "a_3"]);
    }

    #[test]
    fn values_have_the_types_of_rust_and_words_for_the_rest() {
        let types = json!({
            "Mood": {"oneOf": [{"const": "Calm"}, {"const": "Angry"}]},
            "Shot": {"type": "object", "properties": {"by": {}, "at": {}}},
        });
        for (schema, kind, said) in [
            (json!({"type": "boolean"}), "bool", "true or false"),
            (json!({"type": "integer", "minimum": 0}), "u64", "a whole number from 0"),
            (json!({"type": "integer", "minimum": -3.0, "maximum": 4.5}), "i64", "a whole number from -3 to 4.5"),
            (json!({"type": "number", "maximum": 5.0}), "f64", "a number up to 5"),
            (json!({"anyOf": [{"type": "number"}, {"type": "null"}]}), "Option<f64>", "a number, or nothing"),
            (json!({"anyOf": [{"$ref": "#/$defs/Mood"}, {"type": "null"}]}), "Option<&str>", "one of `Calm`"),
            (json!({"$ref": "#/$defs/Mood"}), "&str", "one of `Calm`, `Angry`"),
            (json!({"$ref": "#/$defs/Shot"}), "Value", "an object with `by`, `at`"),
            (
                json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}),
                "[f64; 3]",
                "3 numbers",
            ),
            (
                json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 4}),
                "Value",
                "JSON such as",
            ),
            (json!({}), "Value", "any value"),
        ] {
            assert_eq!(Kind::written(Kind::of(&schema, &types)), kind, "{schema}");
            assert!(words(&schema, &types).starts_with(said), "{}", words(&schema, &types));
        }
        let long = json!({"enum": ["é".repeat(400)]});
        assert!(words(&long, &types).chars().count() < WORDS + 4);
    }

    /// Every text that a game can say is one that would end a comment or a text and go on with code.
    #[test]
    fn no_text_of_a_game_gets_out_of_its_comment_or_its_quotes() {
        let evil = "x\\\"*/`\r\u{2028}\u{202e}\nfn evil() {} //{0}";
        let schema = json!({"type": "number", "description": evil, "minimum": evil, "default": evil});
        let names = json!({"description": evil, "oneOf": [{"const": evil}]});
        let open = json!({"description": evil, "properties": {(evil): {}}, "pattern": evil});
        let mut api = json!({
            "game": evil, "version": evil, "world": "world", "limits": {"fuel": evil, "parts": [evil], "kept": {(evil): evil}},
            "paths": {}, "commands": {}, "prefabs": {(evil): {"right": evil}}, "questions": {(evil): open},
            "others": [{"in": evil, "right": evil, "why": evil}], "$defs": {(evil): names},
        });
        for (at, schema) in
            [schema, names, open, json!({"$ref": format!("#/$defs/{evil}")}), json!([evil])].iter().enumerate()
        {
            let one = json!({"schema": schema, "read": [evil, evil], "write": [evil], "seen": [evil], "named": evil});
            for path in [format!("world/*/{evil}{at}"), format!("{evil}{at}/*/a"), format!("{evil}{at}")] {
                api["paths"][path] = one.clone();
            }
            api["commands"][format!("{evil}{at}")] = json!({"about": evil, "takes": schema});
        }
        api["commands"][evil] = json!({"about": evil});
        let text = code(&api);
        assert!(!text.contains(['\r', '\u{2028}', '\u{202e}']));
        let mut found = 0;
        for line in text.lines() {
            found += usize::from(line.contains("evil()"));
            if line.trim_start().starts_with("//") {
                continue;
            }
            let (mut inside, mut left, mut all) = (false, String::new(), line.chars());
            while let Some(c) = all.next() {
                match c {
                    '\\' if inside => drop(all.next()),
                    '"' => inside = !inside,
                    _ if !inside => left.push(c),
                    _ => {}
                }
            }
            assert!(!inside && !left.contains("evil()"), "{line}");
        }
        assert!(found > 50, "{found}\n{text}");
    }

    #[test]
    fn stars_in_a_path_are_given_by_name() {
        let (_, place, given) = place("world/*/bag/*/count", true);
        assert_eq!(place, r#"&format!("world/{entity}/bag/{key_2}/count")"#);
        assert_eq!(given, ["entity", "key_2"]);
    }
}
