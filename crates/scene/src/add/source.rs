//! A substituted table can give every descendant the same offset. Follow the
//! actual node through the resolved tree, then the same keys in the inputs.
use super::{Data, File, Node, Scenes, VALUES};

#[derive(Clone, Copy)]
enum Step<'a> {
    Field(&'a str),
    Item(usize),
}

impl Step<'_> {
    fn get(self, node: &Node) -> Option<&Node> {
        match self {
            Self::Field(key) => node.get(key),
            Self::Item(index) => node.list()?.get(index),
        }
    }
}

fn path<'a>(node: &'a Node, keys: &mut Vec<Step<'a>>, matches: &impl Fn(&Node) -> bool) -> bool {
    let mut visit = |step, child| {
        keys.push(step);
        if path(child, keys, matches) || matches(child) {
            return true;
        }
        keys.pop();
        false
    };
    match &node.data {
        Data::Table(table) => table.iter().any(|(key, child)| visit(Step::Field(key), child)),
        Data::List(items) => items.iter().enumerate().any(|(i, child)| visit(Step::Item(i), child)),
        Data::Value(_) => false,
    }
}

struct Writer<'a> {
    /// Where the value itself is written.
    file: &'a File,
    at: u32,
    /// The declaration of the field. It can refer to a value in another file.
    declaration: (&'a File, u32),
    /// Later assignments win. For members of the same table constant, compare
    /// assignments inside that constant. A local edit always overrides them.
    order: (usize, usize),
}

pub(crate) struct AliasOrder<'a> {
    pub first_wins: bool,
    pub earlier: &'a File,
    pub later: &'a File,
    pub key: u32,
}

impl Scenes {
    pub(crate) fn source<'a>(&'a self, file: &'a File, at: u32) -> (&'a File, u32) {
        self.source_for(file, at, None)
    }

    pub(crate) fn source_for<'a>(&'a self, file: &'a File, at: u32, focus: Option<&Node>) -> (&'a File, u32) {
        let Some(sources) = &self.sources else { return (file, at) };
        if !sources.files.contains_key(&file.path) && !sources.files.contains_key(VALUES) {
            return (file, at);
        }
        let mut keys = Vec::new();
        if let Some(wanted) = focus {
            if !std::ptr::eq(wanted, &file.root) && !path(&file.root, &mut keys, &|node| std::ptr::eq(node, wanted)) {
                // A maker supplied the node. Its spot still belongs to the file.
                return self.source(file, at);
            }
        } else if !path(&file.root, &mut keys, &|node| node.key == at || node.at == at) {
            return (file, at);
        }
        self.writer(file, &keys).map_or((file, at), |writer| (writer.file, writer.at))
    }

    fn writer<'a>(&'a self, file: &'a File, keys: &[Step<'_>]) -> Option<Writer<'a>> {
        let sources = self.sources.as_ref()?;
        let inputs = |key: &str| sources.files.get(key).map_or(&[][..], Vec::as_slice).iter().enumerate().rev();
        let original = |key: &str, keys: &[Step<'_>]| {
            let lookup = |source: &'a File, order| {
                let node = keys.iter().try_fold(&source.root, |node, step| step.get(node))?;
                Some((source, node.key, order))
            };
            inputs(key)
                .find_map(|(i, source)| lookup(source, i + 1))
                .or_else(|| self.files.get(key).and_then(|source| lookup(source, 0)))
        };
        let resolve = |source: &'a File, order| {
            let mut node = &source.root;
            for (index, step) in keys.iter().enumerate() {
                node = step.get(node)?;
                if let Some(text) = source.text.get(node.at as usize..).and_then(|t| t.strip_prefix(['"', '\'']))
                    && let Some(name) = text.strip_prefix('$').and_then(|s| s.split(['"', '\'']).next())
                    && !name.starts_with('$')
                {
                    let local = file.root.get("values").and_then(|v| v.get(name)).is_some();
                    let (path, mut fields) = if local {
                        (file.path.as_str(), vec![Step::Field("values"), Step::Field(name)])
                    } else {
                        (VALUES, vec![Step::Field(name)])
                    };
                    let rest = &keys[index + 1..];
                    fields.extend_from_slice(rest);
                    let (file, at, inner) = original(path, &fields).unwrap_or((source, node.key, 0));
                    let (declaration, inner) =
                        if rest.is_empty() { ((source, node.key), 0) } else { ((file, at), inner) };
                    return Some(Writer { file, at, declaration, order: (order, inner) });
                }
            }
            Some(Writer { file: source, at: node.key, declaration: (source, node.key), order: (order, 0) })
        };
        inputs(&file.path).find_map(|(i, source)| resolve(source, i + 1)).or_else(|| resolve(file, 0))
    }

    /// Only different declarations have precedence. Two spellings in one
    /// table still go to the strict reader, which diagnoses the ambiguity.
    pub(crate) fn alias_order<'a>(&'a self, file: &'a File, a: &Node, b: &Node) -> Option<AliasOrder<'a>> {
        let sources = self.sources.as_ref()?;
        if !sources.files.contains_key(&file.path) && !sources.files.contains_key(VALUES) {
            return None;
        }
        let written = |wanted| {
            let mut keys = Vec::new();
            path(&file.root, &mut keys, &|node| std::ptr::eq(node, wanted)).then(|| self.writer(file, &keys))?
        };
        let (a, b) = (written(a)?, written(b)?);
        let (first_wins, earlier, later) = match a.order.cmp(&b.order) {
            std::cmp::Ordering::Less => (false, a.declaration, b.declaration),
            std::cmp::Ordering::Greater => (true, b.declaration, a.declaration),
            std::cmp::Ordering::Equal => return None,
        };
        Some(AliasOrder { first_wins, earlier: earlier.0, later: later.0, key: later.1 })
    }
}
