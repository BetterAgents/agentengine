//! The file and the line of a layer that a place in a resolved file comes from.
use crate::Scenes;
use crate::build::FAULTS;
use crate::file::{Data, File, Node, VALUES};
use agentengine_core::Fault;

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

/// The way to the first node that fits. A constant gives everything in it the same offset, so the inner ones come first.
fn path<'a>(node: &'a Node, keys: &mut Vec<Step<'a>>, fits: &impl Fn(&Node) -> bool) -> bool {
    let mut visit = |step, child| {
        keys.push(step);
        if path(child, keys, fits) || fits(child) {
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

/// Where the last text before `at` begins. A mistake in a long text is told at its letter.
fn text_before(node: &Node, at: u32) -> Option<u32> {
    match &node.data {
        Data::Table(table) => table.values().filter_map(|child| text_before(child, at)).max(),
        Data::List(items) => items.iter().filter_map(|child| text_before(child, at)).max(),
        Data::Value(_) => (node.at <= at && node.text().is_some()).then_some(node.at),
    }
}

impl Scenes {
    /// Whether a layer changes or adds this file.
    pub(crate) fn is_layered(&self, path: &str) -> bool {
        self.sources.as_ref().is_some_and(|sources| sources.files.contains_key(path))
    }

    /// How many of these files are. Only they count towards the depth that a layer can have.
    pub(crate) fn layered_in(&self, paths: &[String]) -> usize {
        if self.sources.is_some() { paths.iter().filter(|path| self.is_layered(path)).count() } else { 0 }
    }

    /// A fault at the place where somebody can correct it.
    pub(crate) fn fault(&self, file: &File, at: u32, cause: impl std::fmt::Display, fix: impl Into<String>) -> Fault {
        let (file, at) = self.source(file, at, None);
        file.fault(at, cause, fix)
    }

    /// A fault of a whole file belongs to the layer that has it.
    pub(crate) fn blame(&self, mut fault: Fault) -> Fault {
        if let Some(file) = self.files.get(&fault.file).filter(|_| fault.line == 0) {
            fault.file.clone_from(&self.source(file, 0, None).0.path);
        }
        fault
    }

    /// The mistakes in the text of a file, each in the layer that has made it.
    pub(crate) fn mistakes(&self, file: &File) -> Vec<Fault> {
        let place = |(at, fault): &(u32, Fault)| {
            let (source, from) = self.source(file, *at, None);
            if std::ptr::eq(source, file) {
                return fault.clone();
            }
            let column = format!(" (column {})", file.place(*at).1);
            source.fault(from, fault.cause.strip_suffix(&column).unwrap_or(&fault.cause), fault.fix.clone())
        };
        // To find the layer takes a look at the whole file.
        let most = if self.sources.is_some() { FAULTS } else { usize::MAX };
        file.faults.iter().take(most).map(place).collect()
    }

    /// `node` is exact where a constant gives several the same offset. An offset of 0 alone means the whole file.
    pub(crate) fn source<'a>(&'a self, file: &'a File, at: u32, node: Option<&Node>) -> (&'a File, u32) {
        let Some(sources) = &self.sources else { return (file, at) };
        let inputs = sources.files.get(&file.path);
        if inputs.is_none() && !sources.files.contains_key(VALUES) {
            return (file, at);
        }
        let first = inputs.and_then(|inputs| inputs.first()).map(AsRef::as_ref);
        let mut keys = Vec::new();
        let looked = || {
            super::step(1);
            true
        };
        let known = match node {
            Some(wanted) if std::ptr::eq(wanted, &file.root) => false,
            Some(wanted) => looked() && path(&file.root, &mut keys, &|node| std::ptr::eq(node, wanted)),
            None if at == 0 => false,
            None => looked() && path(&file.root, &mut keys, &|node| node.key == at || node.at == at),
        };
        if known {
            return self.writer(file, &keys).unwrap_or((file, at));
        }
        match (first, node) {
            // The program or a component has made the node, but its offset is one of the file.
            (_, Some(wanted)) if at > 0 && !std::ptr::eq(wanted, &file.root) => self.source(file, at, None),
            (Some(first), _) if at == 0 || first.text == file.text => (first, at),
            (Some(_), _) => match text_before(&file.root, at) {
                Some(begin) if begin < at => self.source(file, begin, None),
                _ => (file, at),
            },
            (None, _) => (file, at),
        }
    }

    /// The last of the layers, or else the game, that says what stands at these keys.
    fn writer<'a>(&'a self, file: &'a File, keys: &[Step<'_>]) -> Option<(&'a File, u32)> {
        let sources = self.sources.as_ref()?;
        // The last first, and then the file as it is, for one that no layer changes.
        let inputs = |path: &str| {
            let layers = sources.files.get(path).into_iter().flat_map(|files| files.iter().rev());
            layers.chain(self.files.get(path)).map(AsRef::as_ref)
        };
        let resolve = |source: &'a File| {
            let mut node = &source.root;
            for (index, step) in keys.iter().enumerate() {
                node = step.get(node)?;
                let text = source.text.get(node.at as usize..).and_then(|text| text.strip_prefix(['"', '\'']));
                let name = text.and_then(|text| text.strip_prefix('$')).and_then(|text| text.split(['"', '\'']).next());
                let Some(name) = name.filter(|name| !name.starts_with('$')) else { continue };
                let is_own = file.root.get("values").and_then(|values| values.get(name)).is_some();
                let path = if is_own { &file.path } else { VALUES };
                let mut fields = if is_own { vec![Step::Field("values")] } else { Vec::new() };
                fields.push(Step::Field(name));
                fields.extend_from_slice(&keys[index + 1..]);
                let find = |file: &'a File| {
                    let node = fields.iter().try_fold(&file.root, |node, step| step.get(node))?;
                    Some((file, node.key))
                };
                return Some(inputs(path).find_map(find).unwrap_or((source, node.key)));
            }
            Some((source, node.key))
        };
        inputs(&file.path).find_map(resolve)
    }
}
