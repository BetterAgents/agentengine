//! A static inventory. Dynamic keys are outside it, so an unused entry is a suggestion only.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
struct Keys {
    used: BTreeSet<String>,
    speakers: BTreeSet<String>,
}

impl Visit<'_> for Keys {
    fn visit_macro(&mut self, call: &syn::Macro) {
        // format!, println!, vec! and similar macros take comma-separated Rust expressions.
        let args = syn::punctuated::Punctuated::<Expr, syn::Token![,]>::parse_terminated;
        if let Ok(expressions) = call.parse_body_with(args) {
            for expr in &expressions {
                self.visit_expr(expr);
            }
        }
    }

    fn visit_expr_method_call(&mut self, call: &ExprMethodCall) {
        if let Some(key) = call.args.get(1).and_then(literal) {
            match (call.method.to_string().as_str(), call.args.len()) {
                ("text", 2) | ("format" | "plural", 3) | ("render", 4) => {
                    self.used.insert(key);
                }
                ("line", 2) => self.message(&key),
                _ => {}
            }
        }
        visit::visit_expr_method_call(self, call);
    }
}

impl Keys {
    fn message(&mut self, text: &str) {
        if let Some(key) = text.strip_prefix('$')
            && key.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && key.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            self.used.insert(key.to_owned());
        }
    }

    fn dialogue(&mut self, text: &str) {
        for line in text.lines().map(str::trim).filter(|s| !s.starts_with('#')) {
            let text = if let Some(choice) = line.strip_prefix('>') {
                for tag in choice.split('[').skip(1) {
                    if let Some(needs) = tag.strip_prefix("needs ")
                        && let Some((_, reason)) = needs.split_once(':')
                        && let Some((reason, _)) = reason.split_once(']')
                    {
                        self.message(reason.trim());
                    }
                }
                choice
            } else if let Some((head, text)) = line.split_once(':') {
                // Story controls also end with a colon. A mood belongs to the line, not the speaker.
                let head = head.trim();
                if matches!(head, "once" | "else" | "random" | "in turn") {
                    continue;
                }
                let name = head.split_once('(').map_or(head, |(name, _)| name.trim());
                if !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-')) {
                    continue;
                }
                if !name.is_empty() {
                    self.speakers.insert(format!("speaker.{name}"));
                }
                text
            } else {
                continue;
            };
            self.message(text.split('[').next().unwrap_or_default().trim());
        }
    }
}

type Tables = BTreeMap<String, BTreeSet<String>>;

pub(super) fn inventory(root: &Path) -> Result<(Tables, BTreeSet<String>)> {
    let mut keys = Keys::default();
    let mut tables = Tables::new();
    for folder in ["src", "assets"] {
        let dir = root.join(folder);
        if !dir.is_dir() || dir.is_symlink() {
            continue;
        }
        let mut files = crate::kept::files(&dir).map_err(|e| Problem::file(&dir, &e))?;
        files.sort();
        for file in files {
            let path = dir.join(&file);
            if !path.is_file() || path.is_symlink() {
                continue;
            }
            let read = || fs::read_to_string(&path).map_err(|e| Problem::file(&path, &e));
            match (folder, file.extension().and_then(|s| s.to_str())) {
                ("src", Some("rs")) => {
                    let code = read()?;
                    let source = syn::parse_file(&code).map_err(|e| {
                        Problem::no(format!("src/{}: {e}", file.display()))
                            .fix("repair the Rust file to count its keys")
                    })?;
                    keys.visit_file(&source);
                }
                ("assets", Some("txt")) if file.starts_with("dialogues") => keys.dialogue(&read()?),
                ("assets", Some("toml")) => {
                    let is_table = file.parent() == Some(Path::new("texts"));
                    let text = read()?;
                    if !is_table && !text.contains("beat") {
                        continue;
                    }
                    let data = toml::from_str::<toml::Table>(&text).map_err(|e| {
                        Problem::no(format!("assets/{}: {e}", file.display())).fix("repair the TOML file")
                    })?;
                    if is_table {
                        let lang = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        tables.insert(lang, data.keys().cloned().collect());
                    } else if let Some(beats) = data.get("beat").and_then(toml::Value::as_array) {
                        for beat in beats {
                            if let Some(name) = beat.get("speaker").and_then(toml::Value::as_str) {
                                keys.speakers.insert(format!("speaker.{name}"));
                            }
                            if let Some(line) = beat.get("say").and_then(toml::Value::as_str) {
                                keys.message(line);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if tables.is_empty() {
        return Err(Problem::no("no language tables in assets/texts")
            .fix("create assets/texts/en.toml or use `agentengine texts --lift`"));
    }
    let all: BTreeSet<_> = tables.values().flatten().cloned().chain(keys.used.iter().cloned()).collect();
    keys.used.extend(keys.speakers.intersection(&all).cloned());
    for present in tables.values_mut() {
        *present = all.difference(present).cloned().collect();
    }
    Ok((tables, all.difference(&keys.used).cloned().collect()))
}

pub(super) fn show(context: &mut Context) -> Result<()> {
    let (missing, unused) = inventory(&context.folder)?;
    let count: usize = missing.values().map(BTreeSet::len).sum();
    let unit = if missing.len() == 1 { "language" } else { "languages" };
    let mut lines = vec![format!("{} {unit}, {count} missing, {} unused by literal key", missing.len(), unused.len())];
    for (language, keys) in &missing {
        lines.extend(keys.iter().map(|key| format!("assets/texts/{language}.toml: missing {key}")));
    }
    lines.extend(unused.iter().map(|key| format!("unused: {key}")));
    context.answer(lines, &json!({"missing":missing,"unused":unused}), "`--all`");
    Ok(())
}

/// Leave other modules alone. Their methods need not have the game's language or catalog in scope.
pub(super) fn helpers(root: &Path, edited: &str) -> Result<Vec<String>> {
    #[derive(Default)]
    struct Locations(Vec<usize>);
    impl Visit<'_> for Locations {
        fn visit_signature(&mut self, sig: &syn::Signature) {
            if display_arg(sig).is_some() {
                self.0.push(sig.ident.span().start().line);
            }
        }
    }
    let dir = root.join("src");
    let mut files = crate::kept::files(&dir).map_err(|e| Problem::file(&dir, &e))?;
    files.sort();
    let mut helpers = Vec::new();
    for file in files {
        let path = dir.join(&file);
        if file.extension().is_none_or(|s| s != "rs")
            || path == root.join(edited)
            || path.is_symlink()
            || !path.is_file()
        {
            continue;
        }
        let code = fs::read_to_string(&path).map_err(|e| Problem::file(&path, &e))?;
        let tree = syn::parse_file(&code).map_err(|e| {
            Problem::no(format!("src/{}: {e}", file.display())).fix("repair the Rust file to find display helpers")
        })?;
        let mut found = Locations::default();
        found.visit_file(&tree);
        found.0.dedup();
        let name = file.to_string_lossy().replace('\\', "/");
        helpers.extend(found.0.iter().map(|line| format!("src/{name}:{line}")));
    }
    Ok(helpers)
}
