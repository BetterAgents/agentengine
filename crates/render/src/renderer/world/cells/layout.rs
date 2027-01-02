//! One walk of the scene for all cameras. Claims are made in scene order. Draw
//! lists run by cell name, keeping the original ordinal for ties in a blend.
use super::*;
use crate::renderer::batch::asleep;

pub(super) struct Member {
    pub id: NodeId,
    pub pose: Pose,
    revision: u64,
    /// None outside cells. The door flag affects upload priority.
    door: Option<bool>,
    lamp: bool,
    surface: bool,
}

#[derive(Default)]
pub(super) struct Groups {
    pub cells: BTreeMap<Arc<str>, Vec<usize>>,
    outside: Vec<usize>,
    lamps: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Layout {
    pub members: Vec<Member>,
    pub groups: Arc<Groups>,
}

impl Layout {
    /// When only poses or material values changed, the scene visit can use
    /// the same groups. The ordered IDs also catch visibility changes made
    /// through a parent, or a node moving to a different layer.
    pub fn new(scene: &Scene, layers: u32, previous: Option<&Self>) -> (Self, bool) {
        let mut members = Vec::with_capacity(previous.map_or_else(|| scene.len(), |p| p.members.len()));
        let mut stable = previous;
        let mut untouched = true;
        scene.visit(layers, |id, node, pose| {
            if asleep(node) || matches!(node.content, Content::Group) && scene.cell(id).is_none() {
                return;
            }
            let revision = scene.revision(id).unwrap_or_default();
            let lamp = matches!(node.content, Content::Light(_));
            let door = if let Some(old) = stable.and_then(|p| p.members.get(members.len()))
                && old.id == id
                && old.lamp == lamp
            {
                untouched &= old.door.is_none() || old.revision == revision;
                old.door
            } else {
                stable = None;
                scene.cell(id).map(|c| c.door)
            };
            let surface = !lamp && !matches!(node.content, Content::Group);
            members.push(Member { id, pose, revision, door, lamp, surface });
        });
        if let Some(old) = stable.filter(|p| p.members.len() == members.len()) {
            return (Self { members, groups: old.groups.clone() }, untouched);
        }
        let mut groups = Groups::default();
        // Avoid looking up a string in the ordered table for every patch of ground.
        let mut known: HashMap<&Arc<str>, usize> = HashMap::new();
        let mut cells: Vec<(Arc<str>, Vec<usize>)> = Vec::new();
        // Most follow another one of their cell.
        let mut last: Option<(&Arc<str>, usize)> = None;
        for (i, member) in members.iter().enumerate() {
            if let Some(cell) = scene.cell(member.id) {
                let at = last.filter(|(name, _)| Arc::ptr_eq(name, &cell.name)).map_or_else(
                    || {
                        *known.entry(&cell.name).or_insert_with(|| {
                            cells.push((cell.name.clone(), Vec::new()));
                            cells.len() - 1
                        })
                    },
                    |(_, at)| at,
                );
                cells[at].1.push(i);
                last = Some((&cell.name, at));
            } else {
                groups.outside.push(i);
            }
            if member.lamp {
                groups.lamps.push(i);
            }
        }
        groups.cells = cells.into_iter().collect();
        (Self { members, groups: Arc::new(groups) }, false)
    }

    /// A parent's transform changes child poses but not the bytes to stream.
    /// Leaving the scene, a layer or a visible subtree changes membership.
    pub fn same(&self, old: &Self, name: &Arc<str>, now: &[usize]) -> bool {
        let Some(before) = old.groups.cells.get(name) else { return false };
        now.len() == before.len()
            && now.iter().zip(before).all(|(&i, &j)| {
                let (a, b) = (&self.members[i], &old.members[j]);
                a.id == b.id && a.revision == b.revision && a.door == b.door
            })
    }
}

impl Frame {
    /// A lamp can enter or leave without changing the order of any surfaces.
    /// Check both scene order (ties in a blend) and membership within cells.
    pub(in crate::renderer) fn same_surfaces(&self, next: &Self) -> bool {
        fn cells(layout: &Layout) -> impl Iterator<Item = (&str, NodeId)> {
            layout.groups.cells.iter().flat_map(move |(name, group)| {
                group.iter().filter_map(move |&i| {
                    let member = &layout.members[i];
                    member.surface.then_some((name.as_ref(), member.id))
                })
            })
        }
        self.surfaces().eq(next.surfaces()) && cells(&self.layout).eq(cells(&next.layout))
    }

    /// Scene order without lamps, before filtering for an individual camera.
    pub(in crate::renderer) fn surfaces(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.layout.members.iter().filter(|m| m.surface).map(|m| m.id)
    }

    pub(in crate::renderer) fn visit(
        &self,
        scene: &Scene,
        layers: u32,
        mut visit: impl FnMut(NodeId, &Node, Pose, usize),
    ) {
        let mut see = |i: usize, lamp| {
            let member = &self.layout.members[i];
            let node = &scene[member.id];
            if node.layers & layers != 0 && member.lamp == lamp && !matches!(node.content, Content::Group) {
                visit(member.id, node, member.pose, i);
            }
        };
        for &i in &self.layout.groups.outside {
            see(i, false);
        }
        for (name, group) in &self.layout.groups.cells {
            if !self.waiting.contains(name) && !self.hidden.contains(name) {
                for &i in group {
                    see(i, false);
                }
            }
        }
        // Limit and fade lamps in scene order, even if their cells interleave.
        for &i in &self.layout.groups.lamps {
            if !self.waiting_for(scene, self.layout.members[i].id) {
                see(i, true);
            }
        }
    }
}
