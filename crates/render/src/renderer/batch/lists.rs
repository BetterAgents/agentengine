//! Each cell occupies a run in the CPU lists. Only its own run can change
//! when a member appears. The common material and mesh indices belong to the
//! current view, so references to them are remapped when the runs are joined.
use super::*;
use std::ops::Range;

#[derive(Clone, Default)]
pub(in crate::renderer) struct CellDraws {
    pub(super) name: Option<Arc<str>>,
    /// Object and world node indices in this view.
    pub nodes: Range<usize>,
    /// This cell in the preceding view, even when some members changed.
    pub previous: Option<usize>,
    /// Number of draw records, direct rows and assembly rows per camera.
    pub sizes: [usize; 3],
}

#[derive(Clone, Copy)]
pub(in crate::renderer) struct Link {
    /// Where to find bounds and visibility history, independent of the row buffer.
    pub old: Option<usize>,
    /// The original scene visit and mesh within this node, for blending.
    pub order: (usize, usize),
}

/// Where a mesh or a material is used first: `Link::order`, the pass and the surface.
pub(in crate::renderer) type Use = ((usize, usize), usize, usize);
pub(in crate::renderer) const NEVER: Use = ((usize::MAX, 0), 0, 0);

fn first(uses: &mut Vec<Use>, index: usize, next: Use) {
    if index >= uses.len() {
        uses.resize(index + 1, NEVER);
    }
    uses[index] = uses[index].min(next);
}

#[derive(Clone, Default)]
pub(in crate::renderer) struct Lists {
    pub cells: Vec<CellDraws>,
    pub links: Vec<Link>,
    /// By the index of a mesh and of a material. What no node uses can be missing.
    pub meshes: Vec<Use>,
    pub materials: Vec<Use>,
    pub reused: usize,
    pub changed: usize,
}

impl Lists {
    pub(super) fn cell(&self, name: Option<&Arc<str>>) -> Option<usize> {
        self.cells.binary_search_by(|c| c.name.as_ref().cmp(&name)).ok()
    }

    pub fn replaces(&self, next: &super::super::world::cells::Frame) -> bool {
        self.cells.iter().filter_map(|c| c.name.as_ref()).any(|n| next.waiting.contains(n))
    }
}

pub(super) struct Builder<'a> {
    previous: Option<&'a Batch>,
    lists: Lists,
    /// Only needed when nodes within a cell have changed order.
    index: Option<HashMap<NodeId, Range<usize>>>,
}

impl<'a> Builder<'a> {
    pub fn new(previous: Option<&'a Batch>) -> Self {
        let previous = previous.filter(|b| b.lists.is_some());
        let mut lists = Lists::default();
        if let Some(old) = previous {
            lists.links.reserve(old.instances.len());
        }
        Self { previous, lists, index: None }
    }

    pub fn begin(&mut self, name: Option<&Arc<str>>, id: NodeId, revision: u64) -> Option<Range<usize>> {
        let lists = &mut self.lists;
        let old = self.previous;
        if lists.cells.last().is_none_or(|c| c.name.as_ref() != name) {
            let previous = old.and_then(|b| b.lists.as_ref()?.cell(name));
            let start = lists.links.len();
            lists.cells.push(CellDraws { name: name.cloned(), nodes: start..start, previous, ..Default::default() });
            self.index = None;
        }
        let cell = lists.cells.last()?;
        let old = old?;
        let before = &old.lists.as_ref()?.cells[cell.previous?];
        let objects = &old.instances;
        let at = before.nodes.start + cell.nodes.len();
        let run = if at < before.nodes.end
            && objects[at].id == id
            && (at == before.nodes.start || objects[at - 1].id != id)
        {
            let mut end = at + 1;
            while end < before.nodes.end && objects[end].id == id {
                end += 1;
            }
            at..end
        } else {
            let index = self.index.get_or_insert_with(|| {
                let mut index = HashMap::new();
                for i in before.nodes.clone() {
                    index.entry(objects[i].id).or_insert(i..i).end = i + 1;
                }
                index
            });
            index.get(&id)?.clone()
        };
        // A failed in-place update can have stopped halfway through a
        // multi-pass node. Never accept some of its old passes on their own.
        objects[run.clone()].iter().all(|o| o.edited == revision && o.changed.is_empty()).then_some(run)
    }

    pub fn add(&mut self, objects: &[Object], visit: usize, previous: Option<Range<usize>>) {
        let lists = &mut self.lists;
        let cell = lists.cells.last_mut().expect("a cell is open");
        let start = cell.nodes.end;
        let mut group = 0;
        for (offset, o) in objects[start..].iter().enumerate() {
            group += usize::from(o.pass == 0);
            let old = previous.as_ref().map(|r| r.start + offset);
            let order = (visit, group);
            lists.links.push(Link { old, order });
            first(&mut lists.meshes, o.mesh, (order, 0, 0));
            for (surface, material) in o.materials.iter().enumerate() {
                if let Some(material) = *material {
                    first(&mut lists.materials, material, (order, o.pass, surface));
                }
            }
        }
        lists.reused += usize::from(previous.is_some()) * (objects.len() - start);
        cell.nodes.end = objects.len();
    }

    pub fn finish(mut self, objects: &[Object]) -> Box<Lists> {
        let lists = &mut self.lists;
        lists.cells.retain(|cell| !cell.nodes.is_empty());
        for cell in &mut lists.cells {
            if let Some(old) = self.previous
                && let Some(i) = cell.previous
            {
                let before = &old.lists.as_ref().unwrap().cells[i];
                if lists.links[cell.nodes.clone()].iter().map(|x| x.old).eq(before.nodes.clone().map(Some)) {
                    cell.sizes = before.sizes;
                    continue;
                }
            }
            lists.changed += 1;
            for o in &objects[cell.nodes.clone()] {
                let items = o.materials.iter().filter(|m| o.pass == 0 || m.is_some()).count();
                cell.sizes[0] += items;
                if let Some(slots) = &o.slots {
                    cell.sizes[2] += slots.len() * items;
                } else {
                    cell.sizes[1] += o.multimesh.as_ref().map_or(1, |v| v.len()) * items;
                }
            }
        }
        Box::new(self.lists)
    }
}
