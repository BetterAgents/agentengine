//! Names that appear in the public interface, but have no literal struct definition of their own.
use super::{File, source};

pub(super) fn definition(file: &str, name: &str) -> Option<String> {
    if let Some(text) = source::data(file, name) {
        return Some(text);
    }
    let lines: Vec<_> = file.lines().collect();
    let at = lines.iter().position(|line| {
        line.strip_prefix("pub trait ").is_some_and(|rest| rest.split([' ', ':', '<']).next() == Some(name))
    })?;
    let mut out = vec![lines[at].to_owned()];
    if !lines[at].ends_with('}') {
        out.extend(source::heads(&lines[at + 1..], &["fn ", "type ", "const "]));
        out.push("}".into());
    }
    Some(out.join("\n"))
}

/// The physics crate builds the same code twice. Read its flat names from the re-exports, including the
/// names of the other types in a signature. Do not rename things that only contain one of these words.
pub(super) fn flat(text: &str, exports: &str) -> Option<File> {
    let list = exports.split_once("pub use flat::{")?.1.split_once('}')?.0;
    let mut names: Vec<_> = list.split(',').filter_map(|pair| pair.trim().split_once(" as ")).collect();
    names.extend([("Point", "Vec2"), ("Place", "Transform2"), ("Spin", "f32")]);
    let flat = substitute(text, &names);
    let seen = names.iter().map(|(_, new)| *new).collect::<Vec<_>>().join(", ");
    Some(File { path: "agentengine_game::physics::".into(), text: flat, shown: String::new(), seen: Some(seen) })
}

pub(super) fn substitute(text: &str, names: &[(&str, &str)]) -> String {
    let mut flat = String::new();
    let separator = |c: char| !c.is_alphanumeric() && c != '_';
    for part in text.split_inclusive(separator) {
        let word = part.trim_end_matches(separator);
        flat.push_str(names.iter().find(|(old, _)| *old == word).map_or(word, |(_, new)| new));
        flat.push_str(&part[word.len()..]);
    }
    flat
}

/// A macro body can wrap the parameter list across lines. Keep only declarations at its own indentation.
pub(super) fn declarations(text: &str, indent: &str) -> Vec<String> {
    let mut out = vec![];
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let Some(code) = line.strip_prefix(indent).and_then(|line| line.strip_prefix("pub ")) else { continue };
        let mut code = code.to_owned();
        if code.ends_with('(') {
            for next in lines.by_ref().map(str::trim) {
                if !next.starts_with(')') && !code.ends_with('(') {
                    code.push(' ');
                }
                code.push_str(next);
                if next.ends_with('{') {
                    break;
                }
            }
            code = code.replace(",)", ")");
        }
        out.push(code);
    }
    out
}

pub(super) fn real(text: &str) -> String {
    let mut out = String::new();
    if let Some((_, rest)) = text.split_once("\n    switch! {") {
        for line in rest.lines().map(str::trim).take_while(|line| *line != "}") {
            if let Some(head) = line.strip_suffix(';') {
                out.push_str(&format!("\npub fn {head} {{}}"));
            }
        }
    }
    out
}

/// Read the declarations shared by vectors, quaternions and colours at their macro calls.
/// We only need the parameter names, storage type and dimension, never the operations.
pub(super) fn vectors(file: &str, macros: &str) -> String {
    let mut out = String::new();
    let vectors = file.lines().filter_map(|l| l.split_once("_vector!(")).filter(|(k, _)| matches!(*k, "int" | "float"));
    let storage = file
        .split_once("\nfloat_storage!(\n")
        .and_then(|(_, rest)| rest.lines().map(str::trim).find(|l| l.starts_with(char::is_uppercase)))
        .map(|line| ("storage", line));
    for (kind, args) in vectors.chain(storage) {
        let mut args = args.split(", ");
        let (Some(name), Some(make)) = (args.next(), args.next()) else { continue };
        let (ty, input, mut keys) = match kind {
            "int" => {
                args.next();
                ("i32", "i32", vec!["int_vector"])
            }
            "float" => {
                let mut keys = vec!["float_storage", "componentwise", "lengths", "float_vector"];
                if file.contains(&format!("spatial!({name},")) {
                    keys.push("spatial");
                }
                ("f32", "f64", keys)
            }
            _ => ("f32", "f64", vec!["float_storage"]),
        };
        let Some(count) = args.next() else { continue };
        let fields: Vec<_> = args.filter_map(|s| s.split_once(' ').map(|(f, _)| f)).collect();
        let params = |ty: &str| fields.iter().map(|f| format!("{f}: {ty}")).collect::<Vec<_>>().join(", ");
        out.push_str(&format!("\npub const fn {make}({}) -> {name} {{}}\npub struct {name} {{\n", params(input)));
        for field in &fields {
            let wide = if ty == "i32" { "i64" } else { "f64" };
            out.push_str(&format!("    /// {field}() -> {wide}\n    pub {field}: {ty},\n"));
        }
        out.push_str(&format!("}}\nimpl {name} {{\n"));
        keys.extend(
            ["componentwise", "lengths", "wide_distance"]
                .into_iter()
                .filter(|k| file.contains(&format!("{k}!({name},"))),
        );
        for key in keys {
            let Some((_, rest)) = macros.split_once(&format!("macro_rules! {key} {{")) else { continue };
            let Some((body, _)) = rest.split_once("\n}") else { continue };
            for line in declarations(body, "            ") {
                if let Some((head, _)) = line.split_once(" {")
                    && head.contains("fn ")
                {
                    let head = head.replace("$n", count).replace(&format!("$($f: {ty}),+"), &params(ty));
                    if !head.contains('$') {
                        out.push_str(&format!("    pub {head} {{}}\n"));
                    }
                } else if let Some((head, _)) = line.split_once(" = ")
                    && head.starts_with("const ")
                {
                    out.push_str(&format!("    pub {head};\n"));
                }
            }
        }
        out.push_str("}\n");
    }
    out
}

pub(super) fn rectangles(text: &str) -> String {
    let mut out = String::new();
    let Some((_, rest)) = text.split_once("macro_rules! rectangle {") else { return out };
    let Some((body, calls)) = rest.split_once("\n}") else { return out };
    for args in calls.lines().filter_map(|line| line.strip_prefix("rectangle!(")) {
        let mut args = args.split(", ");
        let (Some(name), Some(vector)) = (args.next(), args.next()) else { continue };
        out.push_str(&format!("\nimpl {name} {{\n"));
        for item in declarations(body, "            ") {
            if let Some((head, _)) = item.split_once(" {") {
                out.push_str(&format!("    pub {} {{}}\n", head.replace("$vector", vector)));
            }
        }
        out.push_str("}\n");
    }
    out
}

/// `pub use blocks::{Block, Blocks}` does not export a function named `blocks`.
fn exported(exports: &str, name: &str) -> bool {
    exports.split("pub use ").skip(1).any(|block| {
        let list = block.split(';').next().unwrap_or("");
        list.split([',', '{', '}']).any(|item| item.trim().rsplit("::").next() == Some(name))
    })
}

/// Names imported together by the prelude, to distinguish e.g. ui::Theme from land::Theme.
pub(super) fn prelude(files: &[File]) -> std::collections::BTreeSet<String> {
    let Some((_, rest)) = files.iter().find_map(|file| file.text.split_once("\npub mod prelude {")) else {
        return Default::default();
    };
    let mut names = std::collections::BTreeSet::new();
    for block in rest.split("\n}").next().unwrap_or("").split("pub use ").skip(1) {
        let Some((module, items)) = block.split(';').next().and_then(|line| line.split_once("::")) else { continue };
        let path = match module {
            "crate" => String::new(),
            "agentengine_core" => "math::".into(),
            _ => format!("{}::", module.trim_start_matches("agentengine_")),
        };
        for name in items.trim_matches(['{', '}']).split(',').map(str::trim).filter(|s| !s.is_empty()) {
            names.insert(format!("agentengine_game::{path}{name}"));
        }
    }
    names
}

/// Public functions, including constructors made by the vector macros.
pub(super) fn function(files: &[File], name: &str) -> Option<String> {
    let (path, name) = super::module(name);
    if name.is_empty()
        || !name.starts_with(char::is_lowercase)
        || !name.chars().all(|c| c.is_alphanumeric() || c == '_')
    {
        return None;
    }
    let needle = format!("fn {name}");
    let mut candidates: Vec<_> =
        files.iter().filter(|file| file.path.ends_with(path) && file.text.contains(&needle)).collect();
    candidates.sort_by_key(|file| file.path.len());
    for file in candidates {
        if file.seen.as_ref().is_some_and(|exports| !exported(exports, name)) {
            continue;
        }
        for line in file.text.lines().filter_map(|line| line.strip_prefix("pub ")) {
            let Some(rest) = line.trim_start_matches("const ").strip_prefix(&needle) else { continue };
            if !rest.starts_with(['(', '<']) {
                continue;
            }
            let Some((signature, _)) = line.split_once(" {") else { continue };
            let mut out = format!("use {}{name};\npub {signature}", file.path);
            if file.path == "agentengine_game::math::"
                && let Some((args, _)) = rest.strip_prefix('(').and_then(|args| args.split_once(')'))
            {
                let args = args
                    .split(", ")
                    .filter_map(|arg| arg.split_once(':').map(|(key, _)| key))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!("\nlet v = {name}({args});"));
            }
            return Some(out);
        }
    }
    None
}
