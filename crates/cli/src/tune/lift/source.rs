//! Parse Rust once per file. All replacements refer to the original bytes, including after non-ASCII text.
use super::*;
use proc_macro2::{Span, TokenStream, TokenTree};
use std::ops::Range;
use syn::visit::{self, Visit};
use syn::{Expr, ItemConst, Lit, UnOp};

pub(super) fn numeric(kind: &str) -> bool {
    matches!(kind, "f32" | "f64" | "i8" | "i16" | "i32" | "i64" | "isize" | "u8" | "u16" | "u32" | "u64" | "usize")
}

// Follow the spelling used by the panel on save, so restoring a whole float restores its patch too.
fn short(text: String) -> String {
    if let Ok(n) = text.parse::<f64>()
        && n.fract() == 0.
        && n.abs() < 1e12
        && n.to_bits() != (-0.0f64).to_bits()
    {
        return (n as i64).to_string();
    }
    text
}

/// TOML has signed 64-bit integers. Tuning reads floats through f64.
pub(super) fn number(digits: &str, kind: &str) -> Option<String> {
    let fits = match kind {
        "f32" => {
            let f = digits.parse::<f32>().ok()?;
            let text = format!("{f:?}");
            return (f.is_finite() && (text.parse::<f64>().ok()? as f32).to_bits() == f.to_bits()).then(|| short(text));
        }
        "f64" => {
            let f = digits.parse::<f64>().ok()?;
            return f.is_finite().then(|| short(format!("{f:?}")));
        }
        "i8" => digits.parse::<i8>().is_ok(),
        "i16" => digits.parse::<i16>().is_ok(),
        "i32" => digits.parse::<i32>().is_ok(),
        "i64" => true,
        "isize" => digits.parse::<isize>().is_ok(),
        "u8" => digits.parse::<u8>().is_ok(),
        "u16" => digits.parse::<u16>().is_ok(),
        "u32" => digits.parse::<u32>().is_ok(),
        "u64" => digits.parse::<u64>().is_ok(),
        "usize" => digits.parse::<usize>().is_ok(),
        _ => false,
    };
    fits.then_some(digits.parse::<i64>().ok()?.to_string())
}

#[derive(Default)]
struct Numbers<'a> {
    found: Vec<(Span, &'a Lit, bool, Option<&'a ItemConst>)>,
    uses: Vec<&'a syn::Ident>,
    block: Option<Range<usize>>,
    scopes: BTreeMap<usize, Range<usize>>,
    annotated: BTreeMap<usize, Span>,
}

fn literal(expr: &Expr) -> Option<(&Lit, bool)> {
    let negative = matches!(expr, Expr::Unary(unary) if matches!(unary.op, UnOp::Neg(_)));
    let inner = match expr {
        Expr::Unary(unary) if negative => &*unary.expr,
        _ => expr,
    };
    let Expr::Lit(lit) = inner else { return None };
    (lit.attrs.is_empty() && matches!(lit.lit, Lit::Float(_) | Lit::Int(_))).then_some((&lit.lit, negative))
}

impl<'a> Visit<'a> for Numbers<'a> {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Some((lit, negative)) = literal(expr) {
            self.found.push((expr.span(), lit, negative, None));
        } else if let Expr::Path(path) = expr
            && let Some(id) = path.path.get_ident()
        {
            self.uses.push(id);
        } else if !matches!(expr, Expr::Const(_)) {
            visit::visit_expr(self, expr);
        }
    }
    fn visit_block(&mut self, block: &'a syn::Block) {
        let previous = self.block.replace(block.span().byte_range());
        visit::visit_block(self, block);
        self.block = previous;
    }
    fn visit_item_mod(&mut self, _: &'a syn::ItemMod) {}
    fn visit_local(&mut self, local: &'a syn::Local) {
        if let syn::Pat::Type(binding) = &local.pat
            && let Some(init) = &local.init
            && literal(&init.expr).is_some()
        {
            self.annotated.insert(init.expr.span().byte_range().start, binding.ty.span());
        }
        visit::visit_local(self, local);
    }
    fn visit_item_const(&mut self, item: &'a ItemConst) {
        if let Some((lit, negative)) = literal(&item.expr) {
            if let Some(scope) = &self.block {
                self.scopes.insert(item.span().byte_range().start, scope.clone());
            }
            self.found.push((item.expr.span(), lit, negative, Some(item)));
        }
    }
    fn visit_item_static(&mut self, _: &'a syn::ItemStatic) {}
    fn visit_impl_item_const(&mut self, _: &'a syn::ImplItemConst) {}
    fn visit_trait_item_const(&mut self, _: &'a syn::TraitItemConst) {}
    fn visit_attribute(&mut self, _: &'a syn::Attribute) {}
    fn visit_type(&mut self, _: &'a syn::Type) {}
    fn visit_pat(&mut self, _: &'a syn::Pat) {}
    fn visit_expr_repeat(&mut self, expr: &'a syn::ExprRepeat) {
        self.visit_expr(&expr.expr);
    }
    fn visit_item_fn(&mut self, fun: &'a syn::ItemFn) {
        if fun.sig.constness.is_none() && fun.sig.ident != "main" {
            self.visit_block(&fun.block);
        }
    }
    fn visit_impl_item_fn(&mut self, fun: &'a syn::ImplItemFn) {
        if fun.sig.constness.is_none() && !matches!(fun.sig.ident.to_string().as_str(), "settings" | "types") {
            self.visit_block(&fun.block);
        }
    }
}

/// A private constant may occur in a pattern, macro, child module or type. Require *every* other occurrence
/// to be an unqualified expression in the same file and scope. Never rewrite by spelling alone.
fn count(stream: TokenStream, id: &syn::Ident) -> usize {
    stream
        .into_iter()
        .map(|token| match token {
            TokenTree::Group(group) => count(group.stream(), id),
            TokenTree::Ident(other) => usize::from(other == *id || other == format!("r#{id}")),
            _ => 0,
        })
        .sum()
}

fn occurrences(folder: &Path, id: &syn::Ident, selected: &Path) -> Result<usize> {
    let mut n = 0;
    for entry in fs::read_dir(folder).map_err(|e| Problem::file(folder, &e))? {
        let file = entry.map_err(|e| Problem::file(folder, &e))?.path();
        if file.is_symlink() {
            return Err(Problem::no(format!("{} is a link", file.display()))
                .fix("lift constants in a source tree without links"));
        }
        if file.is_dir() {
            n += occurrences(&file, id, selected)?;
        } else if file.extension().is_some_and(|ext| ext == "rs") {
            let text = fs::read_to_string(&file).map_err(|e| Problem::file(&file, &e))?;
            if text.contains(&id.to_string()) {
                let tokens =
                    text.parse().map_err(|_| Problem::no(format!("cannot read {} as Rust", file.display())))?;
                let count = count(tokens, id);
                if count > 0 && file != selected {
                    return Err(Problem::no(format!("{} also mentions {id}", file.display()))
                        .fix("give the constant a distinct name, used in one file only"));
                }
                n += count;
            }
        }
    }
    Ok(n)
}

pub(super) fn replace(
    root: &Path,
    file: &str,
    text: &str,
    sites: &[(usize, Option<usize>)],
    lift: &Lift,
    value: &mut Option<String>,
    docs: &mut String,
) -> Result<String> {
    let tree = parse(file, text)?;
    let mut numbers = Numbers::default();
    numbers.visit_file(&tree);
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let read = format!("crate::lifted::VALUES.{}", lift.name);
    for &(line, column) in sites {
        let choices = numbers
            .found
            .iter()
            .filter(|(span, ..)| span.start().line == line && column.is_none_or(|col| span.start().column + 1 == col))
            .collect::<Vec<_>>();
        let &[&(span, lit, negative, item)] = choices.as_slice() else {
            let near = numbers
                .found
                .iter()
                .filter(|(span, ..)| span.start().line.abs_diff(line) <= 3)
                .map(|(span, ..)| {
                    format!("{file}:{}:{} ({})", span.start().line, span.start().column + 1, &text[span.byte_range()])
                })
                .collect::<Vec<_>>();
            return Err(Problem::usage(format!("{file}:{line} has {} matching numbers", choices.len())).fix(format!(
                "give one runtime literal with its column, outside macros, patterns, types, statics, associated constants and setup functions. Nearby: {}",
                near.join(", ")
            )));
        };
        let (digits, suffix, float) = match lit {
            Lit::Float(n) => (n.base10_digits(), n.suffix(), true),
            Lit::Int(n) => (n.base10_digits(), n.suffix(), matches!(n.suffix(), "f32" | "f64")),
            _ => unreachable!(),
        };
        let kind = &lift.kind;
        let declared = item
            .map(|c| c.ty.span())
            .or_else(|| numbers.annotated.get(&span.byte_range().start).copied())
            .map(|ty| &text[ty.byte_range()]);
        if declared.is_some_and(|ty| ty != kind)
            || !suffix.is_empty() && suffix != kind
            || float != kind.starts_with('f')
            || suffix.is_empty() && declared.is_none() && !matches!(kind.as_str(), "i32" | "f64")
        {
            let example = if digits.ends_with('.') { format!("{digits}0") } else { digits.into() };
            return Err(Problem::usage(format!("{file}:{line}: cannot confirm the type {kind}")).fix(format!(
                "match the declared type or give the literal its Rust suffix first, such as {example}_{kind}"
            )));
        }
        let digits = if negative { format!("-{digits}") } else { digits.into() };
        let written = number(&digits, kind).ok_or_else(|| {
            Problem::no(format!("{digits} is out of range for {kind} or TOML"))
                .fix("use a finite float or an integer that fits both its type and i64")
        })?;
        if value.as_ref().is_some_and(|v| v != &written) {
            return Err(
                Problem::usage(format!("{file}:{line} has a different value")).fix("lift only equal numbers together")
            );
        }
        *value = Some(written);
        if let Some(c) = item {
            let id = &c.ident;
            let uses = numbers.uses.iter().filter(|other| ***other == *id).collect::<Vec<_>>();
            let scope = numbers.scopes.get(&c.span().byte_range().start);
            for attr in &c.attrs {
                if !attr.path().is_ident("doc") {
                    return Err(Problem::no(format!("const {id} has {}", &text[attr.span().byte_range()]))
                        .fix("only doc comments can move to the table field"));
                }
                docs.push_str(&format!("    {}\n", &text[attr.span().byte_range()]));
            }
            if uses.iter().any(|other| scope.is_some_and(|range| !range.contains(&other.span().byte_range().start)))
                || !matches!(c.vis, syn::Visibility::Inherited)
                || uses.is_empty()
                || occurrences(&root.join("src"), id, &root.join(file))? != uses.len() + 1
            {
                return Err(Problem::no(format!("cannot move every use of const {id}"))
                    .fix("use a private constant with only direct runtime reads in this file, outside macros, patterns and types"));
            }
            let mut range = c.span().byte_range();
            let begin = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
            if text[begin..range.start].trim().is_empty() && text[range.end..].starts_with('\n') {
                range.start = begin;
                range.end += 1;
            }
            edits.push((range, String::new()));
            for other in uses {
                edits.push((other.span().byte_range(), read.clone()));
            }
        } else {
            edits.push((span.byte_range(), read.clone()));
        }
    }
    let mut next = text.to_owned();
    edits.sort_by_key(|(range, _)| range.start);
    let mut end = next.len();
    for (range, replacement) in edits.into_iter().rev() {
        if range.end > end {
            return Err(Problem::usage("the same number was named twice").fix("give each place once"));
        }
        end = range.start;
        next.replace_range(range, &replacement);
    }
    Ok(next)
}
