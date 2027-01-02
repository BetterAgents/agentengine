//! Move a number to a Tuning table once. Further rounds use the existing panel or file watcher.
use super::*;
use crate::args::Args;
use crate::compile;
use serde_json::json;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use syn::spanned::Spanned;

mod patch;
mod source;
pub(crate) mod texts;

const TABLE: &str = "lifted.toml";
const MODULE: &str = "src/lifted.rs";
const MAIN: &str = "src/main.rs";
const STATE: &str = "src/state.rs";

struct Lift {
    name: String,
    kind: String,
    unit: String,
    sites: Vec<String>,
    target: Vec<String>,
}

impl Lift {
    fn read(words: Vec<Word>) -> Result<Self> {
        let mut args = Args::new("tune", words);
        let sites = args.list("--lift")?;
        let unit = args.text("--unit")?.unwrap_or_default();
        let target = args.text("--bin")?.map(|bin| vec!["--bin".into(), bin]).unwrap_or_default();
        let field = args.need("a name and type, such as gravity:f32")?.text;
        args.end()?;
        let (name, kind) = field.split_once(':').unwrap_or_default();
        if sites.is_empty()
            || !name.starts_with(|c: char| c.is_ascii_lowercase())
            || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
            || syn::parse_str::<syn::Ident>(name).is_err()
            || name == "gen"
            || unit.chars().any(char::is_control)
            || !source::numeric(kind)
        {
            return Err(Problem::usage(
                "a lift needs a site, a snake_case name, a numeric type and at most one line of units",
            )
            .fix("try `tune --lift src/state.rs:97 gravity:f32 --unit m/s²`"));
        }
        Ok(Self { name: name.into(), kind: kind.into(), unit, sites, target })
    }
}

pub(super) fn run(context: &mut Context, words: Vec<Word>) -> Result<()> {
    let lift = Lift::read(words)?;
    let root = &context.folder;
    let (value, changes) = plan(root, &lift)?;
    let check = || {
        let names = changes.keys().map(String::as_str).chain([MAIN]).filter(|&file| file != TABLE && file != MODULE);
        check_sources(context, &lift.target, names)
    };
    check()?;
    let undo = patch::apply(root, &changes, &lift.name, check)?;
    let path = format!("{TABLE}/{}", lift.name);
    let files: Vec<_> = changes.keys().collect();
    let text = vec![
        format!("lifted {path} ({}) = {value} {}", lift.kind, lift.unit),
        format!("built with changes in {}", files.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
        format!("run or restart once. Then edit {TABLE} or use `tune {path} VALUE`. Each read gets the new value."),
        format!("undo before formatting (restore this value first, newest patch first): {undo}"),
    ];
    context.answer(
        text,
        &json!({"path":path,"type":lift.kind,"value":value,"unit":lift.unit,"files":files,"undo":undo}),
        "`--all`",
    );
    Ok(())
}

fn check_sources<'a>(context: &Context, target: &[String], names: impl Iterator<Item = &'a str>) -> Result<()> {
    let built = compile::build(context, target)?;
    let path = built.exe.with_extension("d");
    let deps = fs::read_to_string(&path).map_err(|e| Problem::file(&path, &e))?;
    let inputs = crate::eager::rule(&built.root, deps.trim_end())
        .ok_or_else(|| Problem::no("cannot read the program inputs").fix("build the game in its own folder"))?;
    for name in names {
        if !inputs.contains(&built.root.join(name)) {
            return Err(Problem::no(format!("{} does not build {name}", built.name))
                .fix("select the game's --bin and a file compiled into it"));
        }
    }
    Ok(())
}

fn parse(file: &str, text: &str) -> Result<syn::File> {
    syn::parse_str(text).map_err(|e| {
        Problem::no(format!("{file}:{}: {e}", e.span().start().line)).fix("check the Rust source before lifting")
    })
}

fn read(root: &Path, file: &str) -> Result<Option<String>> {
    let path = root.join(file);
    if path.is_symlink() {
        return Err(Problem::no(format!("{file} is a link")).fix("lift in ordinary files in the game folder"));
    }
    match fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Problem::file(&path, &e)),
    }
}

fn plan(root: &Path, lift: &Lift) -> Result<(String, patch::Changes)> {
    if !root.join("Cargo.toml").is_file() || root.join("src").is_symlink() {
        return Err(
            Problem::usage("expected Cargo.toml and a local src folder").fix("run tune --lift in the game folder")
        );
    }
    let mut sites = BTreeMap::<&str, Vec<_>>::new();
    for site in &lift.sites {
        let parts: Vec<_> = site.split(':').collect();
        let wrong =
            || Problem::usage(format!("invalid place {site}")).fix("give src/state.rs:LINE[:COLUMN], counting from 1");
        let [file, line, rest @ ..] = parts.as_slice() else { return Err(wrong()) };
        let column = match rest {
            [] => None,
            [c] => Some(c.parse().map_err(|_| wrong())?),
            _ => return Err(wrong()),
        };
        if !file.starts_with("src/")
            || !file.ends_with(".rs")
            || *file == MODULE
            || !file.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
            || file.split('/').any(|s| matches!(s, "" | "." | ".."))
            || Path::new(file).ancestors().any(|p| root.join(p).is_symlink())
        {
            return Err(wrong());
        }
        sites.entry(file).or_default().push((line.parse().map_err(|_| wrong())?, column));
    }
    let mut changes = patch::Changes::new();
    let mut value = None;
    let mut docs = String::new();
    for (file, positions) in sites {
        let text =
            read(root, file)?.ok_or_else(|| Problem::usage(format!("no {file}")).fix("give a Rust file in src"))?;
        let next = source::replace(root, file, &text, &positions, lift, &mut value, &mut docs)?;
        changes.insert(file.into(), (Some(text), next));
    }
    let value = value.ok_or_else(|| Problem::usage("no number to lift"))?;
    let old_module = read(root, MODULE)?;
    let old_table = read(root, TABLE)?;
    let first = old_module.is_none() && old_table.is_none();
    let mut table = old_table.clone().unwrap_or_default();
    let mut code = old_module.clone().unwrap_or_else(|| HEADER.into());
    if !first && (!code.starts_with(HEADER) || old_table.is_none() || old_module.is_none()) {
        return Err(Problem::no("lifted.toml or src/lifted.rs already exists")
            .fix("move unrelated files first, or restore the pair from Git"));
    }
    let data = toml::from_str::<toml::Table>(&table)
        .map_err(|e| Problem::no(format!("{TABLE}: {e}")).fix("repair the table first"))?;
    let name = &lift.name;
    if data.contains_key(name) {
        return Err(
            Problem::no(format!("{TABLE} already has {name}")).fix("choose another name or read the existing field")
        );
    }
    if !table.is_empty() && !table.ends_with('\n') {
        table.push('\n');
    }
    let comment = if lift.unit.is_empty() { String::new() } else { format!(" # {}", lift.unit) };
    table += &format!("{name} = {value}{comment}\n");
    let field = format!("{docs}    pub {name}: {},\n", lift.kind);
    if first {
        code.push_str(FOOTER);
    }
    // Keep Cargo from tracking the live file in development, even for playtest --release.
    // A packaged build always ships the final values.
    let start = code.find(DEFAULTS).ok_or_else(|| {
        Problem::no("missing defaults in src/lifted.rs").fix("restore the generated defaults from Git")
    })? + DEFAULTS.len();
    code.insert_str(start, &format!("    \"{name} = {value}\\n\",\n"));
    code.insert_str(HEADER.len(), &field);
    changes.insert(MODULE.into(), (old_module, code));
    changes.insert(TABLE.into(), (old_table, table));
    let mut registered = false;
    for file in [MAIN, STATE] {
        let old = read(root, file)?;
        if old.is_none() && file == STATE {
            continue;
        }
        let Some(text) = old.as_ref() else {
            return Err(Problem::no("no src/main.rs").fix("use the layout of agentengine new"));
        };
        let mut next = changes.get(file).map_or(text, |(_, next)| next).clone();
        let tree = parse(file, &next)?;
        for item in &tree.items {
            if let syn::Item::Impl(game) = item
                && game
                    .trait_
                    .as_ref()
                    .is_some_and(|(_, path, _)| path.segments.last().is_some_and(|s| s.ident == "Game"))
            {
                if registered {
                    return Err(Problem::usage("several Game implementations")
                        .fix("keep one impl Game in src/state.rs or src/main.rs, or make a Tuning without --lift"));
                }
                registered = true;
                register(&mut next, game, first)?;
            }
        }
        if first && file == MAIN {
            next.push_str("\nmod lifted;\n");
        }
        if next != *text {
            changes.insert(file.into(), (old, next));
        }
    }
    if !registered {
        return Err(Problem::no("no impl Game in src/state.rs or src/main.rs")
            .fix("move impl Game to one of these files, or use a Tuning without --lift"));
    }
    Ok((value, changes))
}

const HEADER: &str = "// Added by agentengine tune --lift.\nuse agentengine_game::prelude::*;\n\n#[derive(Reflect)]\npub struct Lifted {\n";
const DEFAULTS: &str = "const TEXT: &str = concat!(\n";
const FOOTER: &str = r#"}

#[cfg(any(test, feature = "packaged"))]
const TEXT: &str = include_str!("../lifted.toml");
#[cfg(not(any(test, feature = "packaged")))]
#[rustfmt::skip]
const TEXT: &str = concat!(
);

pub static VALUES: Tuning<Lifted> = Tuning::new("lifted.toml", TEXT);
"#;

fn register(text: &mut String, game: &syn::ItemImpl, first: bool) -> Result<()> {
    let push = "tables.push(&crate::lifted::VALUES);";
    let wrong = || {
        Problem::no("cannot register lifted.toml in Game::settings")
            .fix("use a named settings argument, keep the existing table registrations and push new ones")
    };
    for item in &game.items {
        if let syn::ImplItem::Fn(fun) = item
            && fun.sig.ident == "settings"
        {
            let Some(syn::FnArg::Typed(param)) = fun.sig.inputs.first() else { return Err(wrong()) };
            let syn::Pat::Ident(arg) = &*param.pat else { return Err(wrong()) };
            let call = format!("{}.{push}", arg.ident);
            let mut tables = Registration { arg: &arg.ident, found: false, discarded: false };
            syn::visit::Visit::visit_block(&mut tables, &fun.block);
            if tables.discarded || tables.found == first {
                return Err(wrong());
            }
            if !first {
                return Ok(());
            }
            text.insert_str(fun.block.brace_token.span.open().byte_range().end, &format!("\n        {call}"));
            return Ok(());
        }
    }
    if !first {
        return Err(wrong());
    }
    text.insert_str(
        game.brace_token.span.open().byte_range().end,
        &format!("\n    fn settings(settings: &mut agentengine_game::Settings) {{\n        settings.{push}\n    }}\n"),
    );
    Ok(())
}

struct Registration<'a> {
    arg: &'a syn::Ident,
    found: bool,
    discarded: bool,
}

impl Registration<'_> {
    fn arg(&self, expr: &syn::Expr) -> bool {
        matches!(expr,syn::Expr::Path(path) if path.path.is_ident(self.arg))
    }
    fn tables(&self, expr: &syn::Expr) -> bool {
        matches!(expr,syn::Expr::Field(field) if self.arg(&field.base) && matches!(&field.member,syn::Member::Named(id) if id=="tables"))
    }
}

impl syn::visit::Visit<'_> for Registration<'_> {
    fn visit_expr(&mut self, expr: &syn::Expr) {
        use syn::Expr;
        match expr {
            Expr::MethodCall(call) if self.tables(&call.receiver) => {
                self.discarded |= !matches!(call.method.to_string().as_str(), "push" | "extend");
                if call.method == "push"
                    && let Some(Expr::Reference(r)) = call.args.first()
                    && let Expr::Path(p) = &*r.expr
                    && p.path.segments.iter().map(|s| &s.ident).eq(["crate", "lifted", "VALUES"])
                {
                    self.found = true;
                }
            }
            Expr::Assign(assign) if matches!(&*assign.left, Expr::Unary(lhs) if self.arg(&lhs.expr)) => {
                self.discarded = true
            }
            _ if self.tables(expr) => self.discarded = true,
            _ => syn::visit::visit_expr(self, expr),
        }
    }
}

#[cfg(test)]
mod tests;
