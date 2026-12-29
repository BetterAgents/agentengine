//! Stable addresses for a cell's draws, direct copies and compacted assemblies.
//! A physical range is never an order key. The CPU still walks the cells in
//! their logical order, even when a new range fills a hole at the beginning.
use super::{Draw, Fault, Instance, Range, Result};
use crate::renderer::batch::Lists;

#[derive(Default)]
pub(super) struct Blocks {
    cells: Vec<[Range<usize>; 3]>,
    pub draws: usize,
    pub direct: usize,
    pub base: usize,
    pub output: usize,
    pub written: usize,
}

/// Keep matching blocks in place. Reuse the smallest available hole before
/// extending the buffer. Drop trailing holes. Compact only when the extra
/// space would exceed half the live data or hit the device limit.
fn place(runs: &mut [Range<usize>], sizes: &[usize], limit: usize) -> usize {
    let mut taken = Vec::new();
    for (run, &size) in runs.iter_mut().zip(sizes) {
        if size != 0 && run.len() >= size {
            run.end = run.start + size;
            taken.push(run.clone());
        } else {
            *run = 0..0;
        }
    }
    taken.sort_unstable_by_key(|r| r.start);
    let mut end = 0;
    let mut holes = Vec::new();
    for run in taken {
        if run.start > end {
            holes.push(end..run.start);
        }
        end = run.end;
    }
    for (run, &size) in runs.iter_mut().zip(sizes) {
        if run.start == run.end && size != 0 {
            if let Some(hole) = holes.iter_mut().filter(|r| r.len() >= size).min_by_key(|r| r.len()) {
                *run = hole.start..hole.start + size;
                hole.start += size;
            } else {
                *run = end..end + size;
                end = run.end;
            }
        }
    }
    let live = sizes.iter().sum::<usize>();
    if end > limit || end > live + live / 2 {
        end = 0;
        for (run, &size) in runs.iter_mut().zip(sizes) {
            *run = end..end + size;
            end = run.end;
        }
    }
    end
}

impl Blocks {
    pub fn new(lists: &Lists, previous: Option<&super::World>, views: usize, limit: u64) -> Result<Self> {
        let capacity = |size: usize| (limit / size as u64).min(u64::from(u32::MAX)) as usize;
        let (draws, rows) = (capacity(size_of::<Draw>()), capacity(size_of::<Instance>()));
        let live: [usize; 3] = std::array::from_fn(|kind| lists.cells.iter().map(|c| c.sizes[kind]).sum());
        if live[0] > draws || live[1] + views * live[2] > rows {
            return Err(Fault::new(format!(
                "The view needs {} draw records and {} instance rows. The device holds {draws} and {rows}",
                live[0],
                live[1] + views * live[2]
            ))
            .fix("Show fewer cells at once or use fewer copies or material passes in each cell"));
        }
        let mut cells: Vec<_> = lists
            .cells
            .iter()
            .map(|c| c.previous.and_then(|i| previous?.blocks.as_ref()?.cells.get(i)).cloned().unwrap_or_default())
            .collect();
        let mut allocate = |kind: usize, factor: usize, limit| {
            let sizes: Vec<_> = lists.cells.iter().map(|c| c.sizes[kind] * factor).collect();
            let mut runs: Vec<_> = cells.iter().map(|c| c[kind].clone()).collect();
            let end = place(&mut runs, &sizes, limit);
            for (cell, run) in cells.iter_mut().zip(runs) {
                cell[kind] = run;
            }
            end
        };
        let draws = allocate(0, 1, draws);
        // The compute pass walks holes too. Their old rows still point to
        // their own destinations, but a smaller transform table could
        // invalidate their draw indices. Pack away the holes on a shrink.
        let bytes = draws.max(1) as u64 * size_of::<Draw>() as u64;
        let shrink = previous.is_some_and(|w| w.table.size() / 4 > bytes);
        let direct = allocate(1, 1, if shrink { live[1] } else { rows - views * live[2] });
        // A little room at the end of the direct prefix keeps assembly
        // destinations stable when a neighbour arrives or leaves.
        let base =
            if live[2] == 0 || direct == 0 { direct } else { direct.next_power_of_two().min(rows - views * live[2]) };
        let output = base + allocate(2, views, rows - base);
        Ok(Self { cells, draws, direct, base, output, written: 0 })
    }
}

/// Entering a new cell changes all three addresses together. Surfaces,
/// further passes and all the views of an assembly stay consecutive.
#[derive(Default)]
pub(super) struct Cursor {
    cell: usize,
    next: usize,
    at: [usize; 3],
}

impl Cursor {
    pub fn enter(&mut self, node: usize, lists: &Lists, blocks: &Blocks) {
        if node != self.next {
            return;
        }
        self.next = lists.cells[self.cell].nodes.end;
        self.at = blocks.cells[self.cell].each_ref().map(|r| r.start);
        self.cell += 1;
    }

    /// Direct draw calls can be joined within the same cell only. Otherwise
    /// the number of calls would depend on which two blocks happened to fit.
    pub fn bank(&self) -> usize {
        self.cell
    }

    /// A retained direct run has the same length and stride as before.
    pub fn retain(&mut self, items: &[super::Item]) -> bool {
        let Some(first) = items.first() else { return false };
        if self.at[0] != first.draw as usize || self.at[1] != first.first_instance as usize {
            return false;
        }
        self.at[0] += items.len();
        self.at[1] += items.len() * first.instances as usize;
        true
    }

    pub fn take(&mut self, assembly: bool, count: usize, views: usize, base: usize) -> (u32, u32) {
        let draw = self.at[0];
        self.at[0] += 1;
        let first = if assembly {
            let i = self.at[2];
            self.at[2] += count * views;
            base + i
        } else {
            let i = self.at[1];
            self.at[1] += count;
            i
        };
        (draw as u32, first as u32)
    }
}

#[cfg(test)]
impl super::World {
    /// The boxes that culling takes, lower and upper corner of each.
    pub(in crate::renderer) fn boxes(&self) -> impl Iterator<Item = [[f64; 3]; 2]> {
        self.nodes.iter().map(|n| [n.bounds.min, n.bounds.max])
    }
    /// The copies behind these calls in the order in which they are drawn: the node, its group, surface and
    /// pass, and the copy. Without addresses, so that lists that lie differently can be compared.
    pub(in crate::renderer) fn drawn(&self, calls: &[super::Call]) -> Vec<(crate::NodeId, [usize; 3], u32)> {
        let mut all = Vec::new();
        for call in calls {
            let mut add = |item: &super::Item, copy| {
                assert_eq!(item.part, call.page, "a call draws a row of another mesh");
                let ((_, group), super::Reverse(surface), super::Reverse(pass)) = item.order;
                all.push((self.nodes[item.node].id, [group, surface, pass], copy));
            };
            if !call.commands.is_empty() {
                // The shadow maps have the same commands, each in a block of its own.
                let start = call.commands.start % self.bank(call.bank).1;
                let item = self.items.iter().find(|i| i.bank == call.bank && i.commands.start == start);
                add(item.expect("the commands of an item"), 0);
                continue;
            }
            for row in call.instances.clone() {
                let own = |i: &&super::Item| {
                    i.commands.is_empty() && (i.first_instance..i.first_instance + i.instances).contains(&row)
                };
                let item = self.items.iter().find(own).expect("a call draws no row of a hole");
                add(item, row - item.first_instance);
            }
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holes_are_reused_and_only_live_rows_must_fit() {
        let mut runs = [5..8, 0..0, 0..3];
        assert_eq!(place(&mut runs, &[3, 2, 3], 8), 8);
        assert_eq!(runs, [5..8, 3..5, 0..3]);
        // The smaller middle range cannot hold its replacement. Pack the
        // three live ranges back to back to stay below the limit.
        assert_eq!(place(&mut runs, &[3, 3, 3], 9), 9);
        assert_eq!(runs, [0..3, 3..6, 6..9]);
        assert_eq!(place(&mut runs, &[0, 0, 2], 9), 2);
        assert_eq!(runs, [0..0, 0..0, 0..2]);
    }

    #[test]
    fn the_same_cell_follows_a_figures_bounds_and_its_new_first_vertex() -> Result<()> {
        use crate::renderer::rows::Rows;
        use crate::{
            Bends, DrawCell, Material, Mesh, Node, Quality, Renderer, Scene, Skin, StreamBudget, Surface, View,
            library::{Glass, Unshaded},
        };
        use agentengine_core::{Transform3D, Vec3};
        use agentengine_gpu::{Gpu, Graph};
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut r = Renderer::new(&gpu, "", Quality { size: [64; 2], shadow_size: 64, ..Default::default() })?;
        let mesh = Mesh::single(Surface {
            positions: vec![Vec3::new(-1., -1., -2.), Vec3::new(0., 1., -2.), Vec3::new(1., -1., -2.)],
            material: Some(Material::new(Unshaded::default())),
            ..Default::default()
        })?;
        let bends = Bends { joints: vec![[0; 4]; 3], weights: vec![[1., 0., 0., 0.]; 3], ..Default::default() };
        let skin = Skin::new(mesh, vec![bends], 1)?;
        let figure = skin.figure();
        let glass = Material::new(Glass::default());
        let mut scene = Scene::new();
        let view = View::default();
        let cell = |name: &str| Some(DrawCell { name: name.into(), door: false });
        let id = scene.add(figure.mesh());
        scene.set_cell(id, cell("a"));
        // Buffers grow by 1, 1, 2, ... Leave the second place of the
        // third sorted buffer free so the next figure starts above zero.
        let others: [_; 3] = std::array::from_fn(|_| {
            let other = scene.add(Node::from(skin.figure().mesh()).material(glass.clone()));
            scene[other].transform.origin.x = 100.;
            scene.set_cell(other, cell("b"));
            other
        });
        let draw = |r: &mut Renderer, graph: &mut Graph, scene: &Scene| -> Result<_> {
            r.stream_cells(&gpu, scene, &[&view], true)?;
            r.draw(&gpu, graph, scene, &view)?.0.wait(&gpu)?;
            let world = &r.last()?.world;
            let item = world.items.iter().find(|item| world.nodes[item.node].id == id).unwrap();
            Ok((world.parts[item.part].base_vertex, r.read_back(&gpu)?))
        };
        // Only these are bent, so the calls after culling must name the right figures.
        let shown = |r: &Renderer| -> Result<Vec<_>> {
            let ids = |calls: Vec<(crate::NodeId, _, _)>| calls.into_iter().map(|c| c.0).collect::<Vec<_>>();
            Ok(r.last()?.order(&view).map(ids).concat())
        };
        r.load_cells(&gpu, StreamBudget::default())?;
        let (before, near) = draw(&mut r, &mut graph, &scene)?;
        assert_eq!(shown(&r)?, [id]);
        r.finish_loading();
        let pipelines = gpu.pipelines_made();
        let away = Transform3D { origin: Vec3::RIGHT * 100., ..Transform3D::IDENTITY };
        figure.pose(&[away], &[])?;
        let (_, empty) = draw(&mut r, &mut graph, &scene)?;
        assert!(shown(&r)?.is_empty());
        assert!(near != empty && empty.chunks_exact(4).all(|p| p == &empty[..4]));
        assert_eq!(r.streamed().unwrap().lists, 0);
        figure.pose(&[Transform3D::IDENTITY], &[])?;
        assert_eq!(draw(&mut r, &mut graph, &scene)?.1, near);
        assert_eq!(shown(&r)?, [id]);
        assert_eq!(r.streamed().unwrap().lists, 0);

        // A transparent use elsewhere moves the same mesh to the sorted
        // buffer. The original node, its cell and its row are untouched.
        let revision = scene.revision(id);
        let extra = scene.add(Node::from(figure.mesh()).material(glass));
        scene[extra].transform.origin.x = 100.;
        // The first cell in list order gets the last row.
        scene.set_cell(extra, cell("0"));
        let (after, pixels) = draw(&mut r, &mut graph, &scene)?;
        assert_ne!(before, after);
        assert_eq!(scene.revision(id), revision);
        let report = r.streamed().unwrap();
        assert_eq!((report.lists, report.reused, report.rows), (1, 4, 1));
        assert_eq!(pixels, near);
        assert_eq!(shown(&r)?, [id]);

        // Leave a hole before the transparent use of the same figure.
        scene[others[2]].visible = false;
        scene[extra].transform.origin.x = 0.4;
        draw(&mut r, &mut graph, &scene)?;
        let world = &r.last()?.world;
        assert_eq!(
            [id, others[1], others[2], extra].map(|n| world.row_of(n)),
            [Some(0..1), Some(2..3), None, Some(4..5)]
        );
        assert_eq!(shown(&r)?, [id, extra]);
        scene[id].transform.origin.x = 100.;
        draw(&mut r, &mut graph, &scene)?;
        assert_eq!(shown(&r)?, [extra]);
        assert_eq!(r.streamed().unwrap().lists, 0);
        figure.pose(&[away], &[])?;
        draw(&mut r, &mut graph, &scene)?;
        assert!(shown(&r)?.is_empty());
        assert_eq!(r.streamed().unwrap().lists, 0);
        assert_eq!(gpu.pipelines_made(), pipelines);
        Ok(())
    }
}
