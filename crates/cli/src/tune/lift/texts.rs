//! Move literal display strings into a language file. Keep the original widget paths for focus and scripts.
use super::*;
use std::ops::Range;
use syn::visit::{self, Visit};
use syn::{Expr, ExprMethodCall, Lit};

mod report;
#[cfg(test)]
mod tests;

const ENGLISH: &str = "assets/texts/en.toml";
const CATALOG: &str = r#"
static EN: agentengine_game::Tuning<agentengine_game::Messages> =
    agentengine_game::Tuning::new("assets/texts/en.toml", include_str!("../assets/texts/en.toml"));
static TEXTS: agentengine_game::Languages = agentengine_game::Languages::new(&[("en", &EN)]);
"#;

pub(crate) fn run(context: &mut Context, args: &mut Args) -> Result<()> {
    if !args.sure("--lift")? {
        args.end()?;
        return report::show(context);
    }
    let target = args.text("--bin")?.map(|bin| vec!["--bin".into(), bin]).unwrap_or_default();
    args.end()?;
    let root = &context.folder;
    let (file, lift) = plan(root)?;
    let check = || check_sources(context, &target, std::iter::once(file));
    check()?;
    let undo = patch::apply(root, &lift.changes, "texts", check)?;
    let mut lines = vec![
        format!("moved {} texts from {file} into {ENGLISH}", lift.count),
        "restart once. Add translations beside en and register each in TEXTS. See `agentengine recipes localised-texts`.".into(),
        format!("undo before formatting or translating: {undo}"),
    ];
    lines.extend(lift.dynamic.iter().map(|line| format!("{file}:{line}: translate this expression by hand")));
    lines.extend(lift.helpers.iter().map(|at| format!("{at}: check this display helper for texts to translate")));
    context.answer(
        lines,
        &json!({"source": file, "table": ENGLISH, "count": lift.count, "dynamic":lift.dynamic, "helpers":lift.helpers, "undo": undo}),
        "`--all`",
    );
    Ok(())
}

struct Plan {
    changes: patch::Changes,
    count: usize,
    dynamic: Vec<usize>,
    helpers: Vec<String>,
}

fn plan(root: &Path) -> Result<(&'static str, Plan)> {
    if !root.join("Cargo.toml").is_file() || ["src", "assets", "assets/texts"].iter().any(|p| root.join(p).is_symlink())
    {
        return Err(Problem::usage("expected Cargo.toml and local src and assets folders")
            .fix("run texts --lift in the game folder, without links to other folders"));
    }
    if read(root, ENGLISH)?.is_some() {
        return Err(Problem::no(format!("{ENGLISH} already exists"))
            .fix("this command starts a new table. Add keys to your existing one by hand"));
    }
    let mut found = None;
    for file in [STATE, MAIN] {
        let Some(text) = read(root, file)? else { continue };
        let mut tree = parse(file, &text)?;
        let mut games = tree.items.extract_if(.., |item| {
            matches!(item, syn::Item::Impl(game) if game.trait_.as_ref()
                .is_some_and(|(_, path, _)| path.segments.last().is_some_and(|s| s.ident == "Game")))
        });
        if let Some(syn::Item::Impl(game)) = games.next() {
            if found.is_some() || games.next().is_some() {
                return Err(Problem::no("several Game implementations").fix("translate each game separately by hand"));
            }
            drop(games);
            found = Some((file, text, game, tree));
        }
    }
    let Some((file, text, game, tree)) = found else {
        return Err(Problem::no("no impl Game in src/state.rs or src/main.rs").fix("use the layout of agentengine new"));
    };
    let mut lift = Strings::default();
    let (mut settings, mut language) = (false, false);
    for item in &game.items {
        let syn::ImplItem::Fn(fun) = item else { continue };
        let name = fun.sig.ident.to_string();
        match name.as_str() {
            "settings" => {
                let wrong = || {
                    Problem::no("cannot register TEXTS in Game::settings")
                        .fix("use a named argument and preserve existing settings and tables")
                };
                let Some(syn::FnArg::Typed(param)) = fun.sig.inputs.first() else { return Err(wrong()) };
                let syn::Pat::Ident(arg) = &*param.pat else { return Err(wrong()) };
                let mut tables = Registration { arg: &arg.ident, found: false, discarded: false };
                tables.visit_block(&fun.block);
                if settings || tables.discarded {
                    return Err(wrong());
                }
                settings = true;
                let at = fun.block.brace_token.span.open().byte_range().end;
                lift.edits.push((at..at, format!("\n        TEXTS.register({});\n", arg.ident)));
            }
            "language" => language = true,
            "ui" | "draw" => lift.function(fun, true),
            _ => {}
        }
    }
    // Only methods on this same game have the language getter and the catalog in scope.
    let game_type = &text[game.self_ty.span().byte_range()];
    for item in &tree.items {
        match item {
            syn::Item::Impl(block) if block.trait_.is_none() => {
                let same = &text[block.self_ty.span().byte_range()] == game_type;
                for member in &block.items {
                    if let syn::ImplItem::Fn(fun) = member {
                        lift.function(fun, same && fun.sig.receiver().is_some());
                    }
                }
            }
            syn::Item::Fn(fun) if display_arg(&fun.sig).is_some() => {
                lift.dynamic.push(fun.sig.ident.span().byte_range().start)
            }
            _ => {}
        }
    }
    lift.dynamic.sort_unstable();
    lift.dynamic.dedup();
    let helpers = report::helpers(root, file)?;
    if lift.entries.is_empty() {
        let problem = Problem::no(format!("no literal widget labels or drawing text to lift in {file}"));
        let lines: Vec<_> =
            line_numbers(&text, lift.dynamic).iter().map(|n| format!("{file}:{n}")).chain(helpers).collect();
        return Err(if lines.is_empty() {
            problem.fix("use a call such as ui.button(\"Play\") in Game::ui")
        } else {
            problem.fix(format!("translate by hand at {}", lines.join(", ")))
        });
    }
    let at = game.brace_token.span.open().byte_range().end;
    let mut methods = String::new();
    if !settings {
        methods
            .push_str("\n    fn settings(settings: &mut agentengine_game::Settings) { TEXTS.register(settings); }\n");
    }
    if !language {
        methods.push_str("\n    fn language(&self) -> &str { TEXTS.language(\"\") }\n");
    }
    lift.edits.push((at..at, methods));
    let at = game.span().byte_range().start;
    lift.edits.push((at..at, CATALOG.into()));
    // Move the reported byte offsets with the code, including insertions on the same line.
    let mut next = String::with_capacity(text.len());
    let mut from = 0;
    let mut pending = lift.dynamic.iter_mut().peekable();
    lift.edits.sort_by_key(|(range, _)| range.start);
    for (range, replacement) in lift.edits {
        while let Some(offset) = pending.next_if(|pos| **pos < range.start) {
            *offset = next.len() + (*offset - from);
        }
        next.push_str(&text[from..range.start]);
        next.push_str(&replacement);
        from = range.end;
    }
    for offset in pending {
        *offset = next.len() + (*offset - from);
    }
    next.push_str(&text[from..]);
    let dynamic = line_numbers(&next, lift.dynamic);
    let mut table = String::new();
    for (key, value) in &lift.entries {
        // JSON strings also quote TOML basic strings, except that TOML forbids a literal DEL.
        let quoted = json!(value).to_string().replace('\u{7f}', "\\u007f");
        table += &format!("{key} = {quoted}\n");
    }
    let changes = BTreeMap::from([(file.into(), (Some(text), next)), (ENGLISH.into(), (None, table))]);
    Ok((file, Plan { changes, count: lift.entries.len(), dynamic, helpers }))
}

fn line_numbers(text: &str, offsets: Vec<usize>) -> Vec<usize> {
    let mut breaks = text.match_indices('\n').peekable();
    let mut line = 1;
    let mut lines = Vec::new();
    for offset in offsets {
        while breaks.next_if(|(at, _)| *at < offset).is_some() {
            line += 1;
        }
        if lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines
}

#[derive(Default)]
struct Strings {
    receiver: String,
    drawing: bool,
    entries: BTreeMap<String, String>,
    edits: Vec<(Range<usize>, String)>,
    dynamic: Vec<usize>,
}

impl Strings {
    fn function(&mut self, fun: &syn::ImplItemFn, supported: bool) {
        let Some((receiver, drawing)) = display_arg(&fun.sig) else { return };
        if !supported {
            self.dynamic.push(fun.sig.ident.span().byte_range().start);
            return;
        }
        self.receiver = receiver;
        self.drawing = drawing;
        self.visit_block(&fun.block);
    }

    fn key(&mut self, value: &str) -> String {
        let words = value.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
        let mut base = words.take(6).collect::<Vec<_>>().join("_").to_ascii_lowercase();
        base.truncate(48);
        if base.is_empty() {
            base = "text".into()
        }
        let mut key = base.clone();
        let mut n = 1;
        while self.entries.get(&key).is_some_and(|old| old != value) {
            n += 1;
            key = format!("{base}_{n}");
        }
        self.entries.insert(key.clone(), value.into());
        key
    }

    fn lift(&mut self, call: &ExprMethodCall) {
        let at = call.method.span().byte_range().start;
        let method = call.method.to_string();
        // Each option is also its own widget path. Ui::default_id applies only to the container.
        if !self.drawing && matches!(method.as_str(), "dropdown" | "tabs" | "rich" | "unit" | "radial" | "table") {
            self.dynamic.push(call.method.span().byte_range().start);
        }
        let (index, named) = match (self.drawing, method.as_str()) {
            (
                false,
                "label" | "heading" | "title" | "banner" | "paragraph" | "caption" | "badge" | "tip" | "placeholder"
                | "toast",
            )
            | (true, "text" | "text_centered" | "text_right" | "text_width") => (0, false),
            (true, "title") => {
                for arg in call.args.iter().take(2) {
                    self.replace(arg, None);
                }
                return;
            }
            (true, "write" | "label" | "width_of") => (1, false),
            (false, "prompt") => (2, false),
            (false, "icon_button") => (1, true),
            (
                false,
                "button" | "menu_item" | "modal" | "progress" | "check" | "toggle" | "selectable" | "slider"
                | "stepper" | "number" | "radio" | "text_field" | "text_area" | "dropdown" | "binding" | "color_picker"
                | "branch",
            ) => (0, true),
            _ => return,
        };
        if let Some(arg) = call.args.get(index) {
            self.replace(arg, named.then_some(at));
        }
    }

    fn replace(&mut self, arg: &Expr, named_at: Option<usize>) {
        let Some(value) = literal(arg) else {
            self.dynamic.push(arg.span().byte_range().start);
            return;
        };
        if value.trim().is_empty() {
            return;
        }
        if named_at.is_some() && !value.chars().any(char::is_alphanumeric) {
            self.dynamic.push(arg.span().byte_range().start);
            return;
        }
        let key = self.key(&value);
        let borrow = if self.drawing { "&" } else { "" };
        self.edits.push((arg.span().byte_range(), format!("{borrow}TEXTS.text(self.language(), \"{key}\")")));
        if let Some(at) = named_at {
            self.edits.push((at..at, format!("default_id({value:?}).")));
        }
    }
}

fn display_arg(sig: &syn::Signature) -> Option<(String, bool)> {
    sig.inputs.iter().find_map(|arg| {
        let syn::FnArg::Typed(arg) = arg else { return None };
        let syn::Pat::Ident(name) = &*arg.pat else { return None };
        let syn::Type::Reference(reference) = &*arg.ty else { return None };
        let syn::Type::Path(ty) = &*reference.elem else { return None };
        let kind = &ty.path.segments.last()?.ident;
        (kind == "Ui" || kind == "Frame").then(|| (name.ident.to_string(), kind == "Frame"))
    })
}

fn literal(expr: &Expr) -> Option<String> {
    if let Expr::Lit(arg) = expr
        && arg.attrs.is_empty()
        && let Lit::Str(s) = &arg.lit
    {
        return Some(s.value());
    }
    None
}

impl Visit<'_> for Strings {
    fn visit_expr_method_call(&mut self, call: &ExprMethodCall) {
        let mut receiver = &*call.receiver;
        while let Expr::MethodCall(prev) = receiver {
            receiver = &prev.receiver;
        }
        if !matches!(receiver,Expr::Path(path) if path.path.is_ident(self.receiver.as_str())) {
            return visit::visit_expr_method_call(self, call);
        }
        self.lift(call);
        if !self.drawing
            && matches!(
                call.method.to_string().as_str(),
                "row"
                    | "column"
                    | "panel"
                    | "grid"
                    | "stack"
                    | "scope"
                    | "hud"
                    | "modal"
                    | "scroll"
                    | "for_player"
                    | "in_view"
                    | "branch"
                    | "clickable"
                    | "tooltip"
                    | "context_menu"
                    | "slot"
                    | "list"
                    | "table"
                    | "frame"
            )
            && let Some(Expr::Closure(add)) = call.args.last()
            && let Some(first) = add.inputs.first()
            && let syn::Pat::Ident(alias) = match first {
                syn::Pat::Type(typed) => typed.pat.as_ref(),
                pat => pat,
            }
        {
            self.visit_expr(&call.receiver);
            for arg in call.args.iter().take(call.args.len() - 1) {
                self.visit_expr(arg);
            }
            let previous = std::mem::replace(&mut self.receiver, alias.ident.to_string());
            self.visit_expr(&add.body);
            self.receiver = previous;
        } else {
            visit::visit_expr_method_call(self, call);
        }
    }
    fn visit_expr_call(&mut self, call: &syn::ExprCall) {
        // Sortable headers use their titles in widget paths.
        if let Expr::Path(path) = call.func.as_ref() {
            let mut parts = path.path.segments.iter().rev();
            if parts.next().is_some_and(|s| s.ident == "new") && parts.next().is_some_and(|s| s.ident == "Column") {
                self.dynamic.push(call.span().byte_range().start);
            }
        }
        visit::visit_expr_call(self, call);
    }
    fn visit_item(&mut self, _: &syn::Item) {}
}
