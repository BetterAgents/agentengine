//! Reuse rows from the previous cell list without writing to its buffers.
use super::{Batch, BindGroup, Bound, HashMap, Image};
use crate::renderer::ScenePass;
use std::{hash::Hash, sync::Arc};

type Kept<'a> = Option<(&'a Bound, &'a BindGroup)>;

pub(super) fn keep<'a>(name: &str, scene: &Batch, pass: &'a ScenePass, revisions: &[u64], kept: &mut [Kept<'a>]) {
    // Batch gives different priorities separate rows and registers each
    // next pass on its own. Only the saved revision describes the old row.
    let old: HashMap<_, _> = pass
        .batch
        .materials
        .iter()
        .enumerate()
        .filter(|(_, m)| m.shader() == name)
        .map(|(i, m)| ((m.key(), m.priority, m.polish), i))
        .collect();
    let mut used = HashMap::new();
    let mut matches = vec![];
    for (i, m) in scene.materials.iter().enumerate().filter(|(_, m)| m.shader() == name) {
        let Some(&j) = old.get(&(m.key(), m.priority, m.polish)) else { continue };
        if revisions[j] != m.revision() {
            continue;
        }
        let entry = pass.materials.bound[j].as_ref().expect("bound material");
        *used.entry(Arc::as_ptr(&entry.table)).or_insert(0usize) += 1;
        matches.push((i, entry));
    }
    for (i, entry) in matches {
        // Repack survivors of a sparse buffer instead of retaining a large
        // allocation for a single row after its neighbours leave.
        if 2 * used[&Arc::as_ptr(&entry.table)] >= entry.table.rows {
            kept[i] = Some((entry, &pass.materials.groups[entry.group]));
        }
    }
}

// The same identity as Image::same. Indices in Textures can move on eviction.
fn identity(image: &Image) -> (std::mem::Discriminant<Image>, usize) {
    let address = match image {
        Image::White | Image::Black => 0,
        Image::Image(p) | Image::Mipmapped(p, _) => Arc::as_ptr(p) as usize,
        Image::Target(p) | Image::Page(p) => Arc::as_ptr(p) as usize,
    };
    (std::mem::discriminant(image), address)
}

/// What two materials need in common to be drawn after each other with the same textures.
pub(in crate::renderer) fn set<'a>(all: &'a super::Materials, bound: &Bound) -> (&'a str, Vec<impl Hash + Eq + use<>>) {
    (&all.kinds[bound.base].name, bound.textures.iter().map(identity).collect())
}

/// Without cells opaque and shadow calls sort by (group, row). Keep the order of a fresh
/// table: texture sets in order of first use, then rows in scene order.
pub(super) fn order(
    name: &str,
    scene: &Batch,
    kept: &[Kept<'_>],
    bound: &mut [Option<Bound>],
    groups: &mut Vec<BindGroup>,
    start: usize,
) {
    let mut sets = HashMap::new();
    let mut order = vec![];
    for (i, _) in scene.materials.iter().enumerate().filter(|(_, m)| m.shader() == name) {
        let entry = bound[i].as_ref().expect("bound material");
        let key = entry.textures.iter().map(identity).collect::<Vec<_>>();
        let next = sets.len();
        order.push((*sets.entry(key).or_insert(next), i));
    }
    order.sort_unstable();
    let fresh = groups.split_off(start);
    let mut last = None;
    for (set, i) in order {
        let entry = bound[i].as_mut().expect("bound material");
        let group = kept[i].map_or_else(|| &fresh[entry.group - start], |(_, group)| group);
        // Start another group index when rows run backwards or change
        // buffers. Without a parameter row, only the textures matter.
        let follows = last.is_some_and(|(old, row)| {
            old == set && (entry.row.is_none() || groups.last() == Some(group) && row < entry.row)
        });
        if !follows {
            groups.push(group.clone());
        }
        last = Some((set, entry.row));
        entry.group = groups.len() - 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DrawCell, Material, Mesh, Node, NodeId, Quality, Renderer, Scene, Surface, View,
        library::{Standard, Unshaded},
    };
    use agentengine_core::{Color, Result, Vec3};
    use agentengine_gpu::{Gpu, Graph};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn tile(scene: &mut Scene, paint: Material) -> Result<NodeId> {
        let mesh = Mesh::single(Surface {
            positions: vec![Vec3::new(-1., -1., -2.), Vec3::new(0., 1., -2.), Vec3::new(1., -1., -2.)],
            ..Default::default()
        })?;
        let id = scene.add(Node::from(mesh).material(paint));
        scene.set_cell(id, Some(DrawCell { name: "tile".into(), door: false }));
        Ok(id)
    }

    fn draw(gpu: &Gpu, r: &mut Renderer, scene: &Scene) -> Result<Vec<(BindGroup, Option<u32>)>> {
        let view = View::default();
        r.stream_cells(gpu, scene, &[&view], true)?;
        r.draw(gpu, &mut Graph::new(gpu, 0)?, scene, &view)?.0.wait(gpu)?;
        let table = &r.last()?.materials;
        Ok(table.bound.iter().flatten().map(|b| (table.groups[b.group].clone(), b.row)).collect())
    }

    #[test]
    fn mixed_cell_rows_keep_the_bindings_and_draw_order_of_each_texture_set() -> Result<()> {
        let gpu = Gpu::headless()?;
        let live = Quality { size: [32; 2], samples: 1, shadow_size: 32, ..Default::default() };
        let still = Quality { exact: true, ..live };
        let mut r = Renderer::new(&gpu, "", live)?;
        r.load_cells(&gpu, Default::default())?;
        let mut scene = Scene::new();
        let other = tile(&mut scene, Material::new(Unshaded::default()))?;
        scene[other].transform.origin.x = -10.;
        let paint = |albedo_texture, emission| {
            Material::new(Standard { albedo_texture, albedo: Color::BLACK, emission, ..Default::default() })
        };
        let image = || Image::rgba8(1, 1, vec![255; 4]);
        let shared = image()?;
        let a = tile(&mut scene, paint(shared.clone(), Color::RED))?;
        let b = tile(&mut scene, paint(image()?, Color::GREEN))?;
        let c = tile(&mut scene, paint(shared.clone(), Color::BLUE))?;
        let changed = paint(Image::Black, Color::WHITE);
        let d = tile(&mut scene, changed.clone())?;
        let old = draw(&gpu, &mut r, &scene)?;
        r.finish_loading();
        let pipelines = gpu.pipelines_made();
        assert_eq!(old[1].0, old[3].0);
        assert_ne!(old[1].0, old[2].0);

        // A new view borrows just three of the four rows. The first texture
        // set now visits the old buffer, the new one, then the old one again.
        r.set_quality(still);
        scene.order(&[c, b, d, a])?;
        changed.edit(|p: &mut Standard| p.albedo_texture = shared)?;
        let mixed = draw(&gpu, &mut r, &scene)?;
        assert_eq!(mixed[1], old[3]);
        assert_eq!(mixed[2], old[2]);
        assert_eq!(mixed[4], old[1]);
        assert_ne!(mixed[3].0, old[4].0);
        let table = &r.last()?.materials;
        let group = |i: usize| table.bound[i].as_ref().unwrap().group;
        assert!(group(1) < group(3) && group(3) < group(4) && group(4) < group(2));

        // Reusing the whole mixed table must also work at a different index.
        scene.remove(other);
        assert_eq!(draw(&gpu, &mut r, &scene)?, mixed[1..]);
        assert_eq!(gpu.pipelines_made(), pipelines);
        let mut fresh = Renderer::new(&gpu, "", still)?;
        fresh.draw(&gpu, &mut Graph::new(&gpu, 0)?, &scene, &View::default())?.0.wait(&gpu)?;
        let pixels = r.read_back(&gpu)?;
        assert!(pixels.chunks_exact(4).any(|p| p[1] > p[0] && p[1] > p[2]));
        assert_eq!(pixels, fresh.read_back(&gpu)?);

        // The last group can become the first, with no new rows at all.
        scene.order(&[b, a, d, c])?;
        let reordered = draw(&gpu, &mut r, &scene)?;
        for (i, j) in [2, 4, 3, 1].into_iter().enumerate() {
            assert_eq!(reordered[i], mixed[j]);
        }
        assert_eq!(r.last()?.materials.bound[0].as_ref().unwrap().group, 0);
        Ok(())
    }

    #[derive(Clone, Default)]
    struct Counted(Arc<AtomicUsize>);
    impl crate::Params for Counted {
        const SHADER: &'static str = "standard_unshaded";
        fn fields(&self) -> Vec<(&'static str, crate::Uniform)> {
            self.0.fetch_add(1, Ordering::Relaxed);
            vec![("albedo", Color::WHITE.into())]
        }
    }

    #[test]
    fn only_changed_rows_are_packed_until_a_buffer_becomes_sparse() -> Result<()> {
        let gpu = Gpu::headless()?;
        let quality = Quality { size: [32; 2], samples: 1, shadow_size: 32, ..Default::default() };
        let mut r = Renderer::new(&gpu, "", quality)?;
        r.load_cells(&gpu, Default::default())?;
        let mut scene = Scene::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut first = Material::new(Counted(calls.clone()));
        let mut next = first.clone();
        next.priority = 1;
        first.next_pass = Some(next.into());
        let pair = tile(&mut scene, first)?;
        let changed = Material::new(Unshaded { albedo: Color::RED });
        let middle = tile(&mut scene, changed.clone())?;
        let last = tile(&mut scene, Material::new(Unshaded::default()))?;
        let old = draw(&gpu, &mut r, &scene)?;
        r.finish_loading();
        assert_eq!(old.len(), 4);
        assert_ne!(old[0].1, old[1].1);
        calls.store(0, Ordering::Relaxed);

        scene.order(&[last, pair, middle])?;
        let moved = draw(&gpu, &mut r, &scene)?;
        assert_eq!(moved[0], old[3]);
        assert_eq!(moved[1..], old[..3]);
        changed.edit(|p: &mut Unshaded| p.albedo = Color::BLUE)?;
        let extra = tile(&mut scene, Material::new(Unshaded::default()))?;
        scene[extra].transform.origin.x = -10.;
        let mixed = draw(&gpu, &mut r, &scene)?;
        assert_eq!(mixed[..3], moved[..3]);
        assert_ne!(mixed[3].0, moved[3].0);
        assert_eq!(mixed[3].0, mixed[4].0);
        assert_ne!(mixed[3].1, mixed[4].1);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        let pixels = r.read_back(&gpu)?;
        assert!(pixels.chunks_exact(4).any(|p| p[2] > p[0] && p[2] > p[1]));

        // Only one of the original four rows remains. The other buffer is full.
        scene.remove(pair);
        let compact = draw(&gpu, &mut r, &scene)?;
        assert_ne!(compact[0].0, old[3].0);
        assert_eq!(compact[1..], mixed[3..]);
        assert_eq!(r.read_back(&gpu)?, pixels);
        changed.edit(|p: &mut Unshaded| p.albedo = Color::RED)?;
        assert_eq!(draw(&gpu, &mut r, &scene)?, compact);
        assert_ne!(r.read_back(&gpu)?, pixels);
        Ok(())
    }
}
