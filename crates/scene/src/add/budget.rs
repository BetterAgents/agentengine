//! Account for the resolved data, in addition to the pack. Bound both the temporary
//! spelling of a merged table and each copy of a local or shared scene constant.
use super::{Data, Node, Overlay, Scenes, VALUES, parse};
use crate::build::{Piece, Template};
use crate::links::Target;
use agentengine_core::{Fault, Result};
use agentengine_reflect::{Kind, Reflect, Value};
use agentengine_world::Later;
use std::collections::BTreeMap;

// Charge a fixed amount per node and key slot on every target.
const NODE: usize = 160;

fn full(path: &str) -> Fault {
    Fault::new("the expanded files exceed the remaining mod budget")
        .at(path, 0)
        .fix("use smaller tables or fewer copies of a shared value")
}

pub(super) fn take(left: &mut usize, path: &str, n: usize) -> Result<()> {
    *left = left.checked_sub(n).ok_or_else(|| full(path))?;
    Ok(())
}

/// Each retained field path has its own copy of every parent key.
pub(super) fn stored_path(left: &mut usize, path: &str, keys: &[String], name: &str) -> Result<()> {
    let size = keys.iter().fold(NODE + name.len(), |total, key| total.saturating_add(32 + key.len()));
    take(left, path, size)
}

/// Bound a dense table or array before decoding its first element. Count punctuation
/// conservatively, also in unfinished input where string boundaries may be wrong.
pub(super) fn syntax(left: usize, path: &str, text: &str) -> Result<()> {
    let count = 1 + text.bytes().filter(|byte| matches!(byte, b'[' | b'=' | b',' | b'.' | b':')).count();
    let nodes = count.saturating_mul(NODE);
    if nodes.saturating_add(text.len()) > left {
        return Err(full(path));
    }
    Ok(())
}

/// A node, its key or position in the parent container, and the variable part of the value.
/// Saturation always exceeds the caller's bounded allowance.
pub(crate) fn bytes(value: &Value) -> usize {
    let mut total = NODE;
    match value {
        Value::Object(table) => {
            for (key, child) in table {
                total = total.saturating_add(key.len()).saturating_add(bytes(child));
            }
        }
        Value::Array(list) => {
            for child in list {
                total = total.saturating_add(bytes(child));
            }
        }
        Value::String(s) => total = total.saturating_add(s.len()),
        _ => {}
    }
    total
}

pub(super) fn tree(left: &mut usize, path: &str, value: &Value) -> Result<()> {
    take(left, path, bytes(value))
}

/// TOML can repeat the full path in each nested table header. Reserve for those headers
/// and for escaped strings before asking a serializer to allocate the result.
pub(super) fn spelling(left: usize, path: &str, value: &Value) -> Result<()> {
    fn quoted(s: &str) -> usize {
        2 + s
            .bytes()
            .map(|b| match b {
                0..=31 | 127 => 6,
                b'"' | b'\\' => 2,
                _ => 1,
            })
            .sum::<usize>()
    }
    fn visit(left: &mut usize, path: &str, value: &Value, prefix: usize) -> Result<()> {
        match value {
            Value::Object(table) => {
                take(left, path, prefix + 8)?;
                for (key, child) in table {
                    let n = quoted(key) + 4;
                    take(left, path, n)?;
                    visit(left, path, child, prefix + n)?;
                }
            }
            Value::Array(list) => {
                take(left, path, 4)?;
                for item in list {
                    visit(left, path, item, prefix)?;
                }
            }
            Value::String(s) => take(left, path, quoted(s) + 6)?,
            _ => take(left, path, 32)?,
        }
        Ok(())
    }
    let mut allowance = left;
    visit(&mut allowance, path, value, 0)
}

type Sizes<'a> = BTreeMap<&'a str, usize>;

fn sizes(values: &Value) -> Sizes<'_> {
    values.as_object().into_iter().flatten().map(|(name, value)| (name.as_str(), bytes(value))).collect()
}

fn copies(left: &mut usize, path: &str, value: &Value, own: &Sizes, shared: &Sizes) -> Result<()> {
    match value {
        Value::Object(table) => {
            for child in table.values() {
                copies(left, path, child, own, shared)?;
            }
        }
        Value::Array(list) => {
            for child in list {
                copies(left, path, child, own, shared)?;
            }
        }
        Value::String(s) => {
            if let Some(name) = s.strip_prefix('$').filter(|name| !name.starts_with('$'))
                && let Some(&n) = own.get(name).or_else(|| shared.get(name))
            {
                take(left, path, n)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// This mirrors the non-recursive substitution in File::parse. Run it before Scenes::with
/// reparses all the untouched files that can also reference a changed values.toml.
pub(super) fn expansions(stock: &Scenes, documents: &BTreeMap<String, Overlay>, left: &mut usize) -> Result<()> {
    let values = documents.get(VALUES).and_then(|doc| doc.text.as_deref()).or_else(|| stock.text(VALUES));
    let constants = values.map(|text| parse(VALUES, text)).transpose()?.unwrap_or_default();
    let shared = sizes(&constants);
    let mut check = |path: &str, text: &str, changed: bool| -> Result<()> {
        if !changed {
            take(left, path, text.len())?;
            syntax(*left, path, text)?;
        }
        let value = parse(path, text)?;
        if !changed {
            tree(left, path, &value)?;
        }
        let own = sizes(&value["values"]);
        for (key, field) in value.as_object().into_iter().flatten() {
            if key != "values" {
                copies(left, path, field, &own, &shared)?;
            }
        }
        Ok(())
    };
    for (path, doc) in documents {
        if path != VALUES
            && let Some(text) = &doc.text
        {
            check(path, text, true)?;
        }
    }
    if documents.contains_key(VALUES) {
        for (path, file) in &stock.files {
            if !file.is_broken && !documents.contains_key(path) {
                check(path, &file.text, false)?;
            }
        }
    }
    Ok(())
}

/// The same immutable template can be checked again, copied to a worker or used by
/// several scenes. Count its largest build once, and each embedding in its caller.
#[derive(Clone, Default)]
pub(crate) struct Copies {
    left: usize,
    templates: BTreeMap<String, usize>,
}

impl Copies {
    pub(crate) fn new(left: usize) -> Self {
        Self { left, ..Self::default() }
    }

    pub(crate) fn reserve(&mut self, template: &str, total: usize) -> bool {
        let known = self.templates.get_mut(template);
        let old = known.as_deref().copied().unwrap_or_default();
        if total <= old {
            return true;
        }
        let Some(left) = self.left.checked_sub(total - old) else { return false };
        self.left = left;
        if let Some(known) = known {
            *known = total;
        } else {
            self.templates.insert(template.into(), total);
        }
        true
    }
}

/// Includes and overrides of a whole list materialize an already substituted
/// declaration again. Count the resolved nodes without copying their strings.
pub(crate) fn declaration(node: &Node) -> usize {
    match &node.data {
        Data::Table(table) => {
            table.iter().fold(NODE, |n, (key, child)| n.saturating_add(key.len()).saturating_add(declaration(child)))
        }
        Data::List(list) => list.iter().fold(NODE, |n, child| n.saturating_add(declaration(child))),
        Data::Value(value) => bytes(value),
    }
}

/// Entity placeholders are short even when they stand for very long names. Resolution
/// may retain each name in the link and in the list of references supplied elsewhere.
pub(crate) fn references(pieces: &[Piece], later: &Later) -> usize {
    let mut total = 0usize;
    let mut sizes = BTreeMap::new();
    for piece in pieces {
        let mut record = |length: usize, path: usize| {
            total = total
                .saturating_add(NODE)
                .saturating_add(piece.name.len())
                .saturating_add(path)
                .saturating_add(length.saturating_mul(2));
        };
        if let Some((name, _)) = &piece.parent {
            record(name.len(), "parent".len());
        }
        for link in &piece.links {
            let path = link.path.iter().fold(link.component.len(), |n, key| n.saturating_add(key.len() + 1));
            for (handle, _) in &link.targets {
                let size = sizes.entry(*handle).or_insert_with(|| later.name(*handle).map_or(0, |name| name.len()));
                record(*size, path);
            }
        }
    }
    total
}

/// The piece, the name index and the set of introduced names can each
/// retain the fully qualified name. Reserve all three before building it.
fn name_bytes(prefix: usize, name: &str) -> usize {
    prefix.saturating_add(1).saturating_add(name.len()).saturating_mul(3)
}

pub(crate) fn part_name(around: &str, name: &str) -> usize {
    NODE.saturating_add(name_bytes(around.len(), name))
}

/// Each embedding also carries the requirements of its prefab.
pub(crate) fn embedding(base: &Template, prefix: usize) -> usize {
    let pieces = cost(&base.pieces, prefix);
    base.needs.iter().fold(pieces, |total, name| total.saturating_add(NODE).saturating_add(name.len()))
}

/// Both the template and the list of inputs for introduced entities can
/// retain the full path, even when one short wildcard names many files.
pub(crate) fn dependency(path: &str) -> usize {
    NODE.saturating_add(path.len().saturating_mul(2))
}

/// Visit the resolved components before cloning the first piece. Inherited data and
/// expanded constants can be much larger than the declaration of a placement.
pub(crate) fn cost(pieces: &[Piece], prefix: usize) -> usize {
    fn item(value: &dyn Reflect) -> usize {
        if value.part_kind() == Kind::Leaf {
            return bytes(&value.to_value());
        }
        let mut total = NODE;
        value.each_part(&mut |part| {
            total = total.saturating_add(part.key.len()).saturating_add(item(part.item));
        });
        total
    }
    let mut total = 0usize;
    for piece in pieces {
        total = total.saturating_add(3 * NODE).saturating_add(name_bytes(prefix, &piece.name));
        if let Some(name) = &piece.prefab {
            total = total.saturating_add(name.len());
        }
        if let Some((name, target)) = &piece.parent {
            total = total.saturating_add(name.len());
            if let Target::Outside(value) = target {
                total = total.saturating_add(value.len());
            }
        }
        for component in &piece.components {
            total = total.saturating_add(item(component.item()));
        }
        for link in &piece.links {
            total = total.saturating_add(bytes(&link.value));
            for (_, target) in &link.targets {
                total = total.saturating_add(NODE);
                if let Target::Outside(value) = target {
                    total = total.saturating_add(value.len());
                }
            }
            for key in &link.path {
                total = total.saturating_add(key.len()).saturating_add(NODE);
            }
        }
    }
    total
}
