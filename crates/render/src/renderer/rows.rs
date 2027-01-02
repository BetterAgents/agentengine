//! What passes that keep the previous picture may rely on about the draw lists.
use crate::NodeId;
use agentengine_gpu::wgpu::Buffer;
use std::ops::Range;

// The passes that need the index are optional. Binding the buffer alone never builds it.
#[allow(dead_code)]
pub(super) trait Rows {
    /// Instance in include/frame.wgsl, in the floating coordinates of this view.
    fn rows(&self) -> &Buffer;
    /// All rows in use by this node, including its surfaces, further passes
    /// and shadow views. Nodes need not be in order or fill the entire buffer.
    fn row_of(&self, node: NodeId) -> Option<Range<u32>>;
    /// Nodes whose position, bend or sway can differ from the previous picture.
    fn moved(&self) -> &[NodeId];
    /// Changes whenever the same node might have a different range.
    fn revision(&self) -> u64;
}

#[cfg(test)]
mod tests {
    use super::Rows;
    use crate::{
        Assembly, Content, Instance, Light, Material, Mesh, MultiMesh, Part, Quality, Renderer, Scene, Spot, Surface,
        View, library::Unshaded,
    };
    use agentengine_core::{Result, Vec3};
    use agentengine_gpu::{Gpu, Graph, wgpu::BufferUsages};
    use std::sync::Arc;

    fn renderer(gpu: &Gpu) -> Result<Renderer> {
        Renderer::new(gpu, "", Quality { size: [32, 32], shadow_size: 64, ..Quality::default() })
    }

    fn face(material: Material) -> Surface {
        Surface {
            positions: vec![Vec3::new(-1., -1., -2.), Vec3::new(0., 1., -2.), Vec3::new(1., -1., -2.)],
            material: Some(material),
            ..Surface::default()
        }
    }

    #[test]
    fn fewer_copies_keep_the_next_draw_in_place() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut kept = renderer(&gpu)?;
        let mut scene = Scene::new();
        let mut view = View::default();
        view.environment.vectors = Some(Default::default());
        let mesh = Mesh::single(face(Material::new(Unshaded::default())))?;
        let copies = [-0.9, -0.3, 0.3, 0.9, 1.2].map(|x| {
            let mut copy = Instance::default();
            copy.transform.origin.x = x;
            copy.transform.basis = copy.transform.basis.scaled_local(Vec3::new(0.2, 0.2, 1.));
            copy
        });
        let id = scene.add(MultiMesh::new(mesh.clone(), copies[..4].to_vec()));
        let other = scene.add(mesh);
        scene[other].transform.origin.y = 0.9;
        let mut revision = 0;
        let mut last = vec![];
        for (step, count) in [4, 2, 3, 1, 4, 5].into_iter().enumerate() {
            let Content::MultiMesh(m) = &mut scene[id].content else { unreachable!() };
            m.instances = copies[..count].to_vec();
            if count == 5 {
                // Regrowth beyond the old run with a changed parent transform
                // must still bake the copies in double precision.
                scene[id].transform.origin.x = -0.17;
            }
            kept.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            kept.recorded_motion().unwrap().presented();
            let picture = kept.read_back(&gpu)?;
            let mut full = renderer(&gpu)?;
            full.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            assert!(picture == full.read_back(&gpu)? && picture != last, "step {step}");
            last = picture;
            let world = &kept.last()?.world;
            if count == 5 {
                assert!(world.items[0].baked);
            }
            let after = if count == 5 { 5 } else { 4 };
            assert_eq!(world.row_of(id), Some(0..count as u32));
            assert_eq!(world.row_of(other), Some(after..after + 1));
            assert_ne!(world.revision(), revision);
            revision = world.revision();
            assert_eq!(kept.rebuilds(), if count == 5 { 2 } else { 1 });
        }
        // A transformed parent still requires a new list.
        let Content::MultiMesh(m) = &mut scene[id].content else { unreachable!() };
        m.visible = Some(2);
        kept.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_eq!(kept.rebuilds(), 3);
        Ok(())
    }

    #[test]
    fn surfaces_and_passes_of_a_node_move_together_without_a_new_list() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut renderer = renderer(&gpu)?;
        let mut scene = Scene::new();
        let view = View::default();
        let plain = Material::new(Unshaded::default());
        let mut two = plain.clone();
        two.next_pass = Some(Arc::new(plain.clone()));
        let copies = Mesh::new(vec![face(two), face(plain.clone())])?;
        let moved = scene.add(MultiMesh::new(copies, vec![Instance::default(); 2]));
        let still = scene.add(Mesh::single(face(plain))?);
        renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        let world = &renderer.last()?.world;
        assert_eq!(world.row_of(moved), Some(0..6));
        assert_eq!(world.row_of(still), Some(6..7));
        assert!(world.moved().is_empty());
        let revision = world.revision();
        let buffer = world.rows().clone();
        assert!(buffer.usage().contains(BufferUsages::COPY_SRC));

        scene[moved].transform.origin.x += 0.2;
        renderer.load(&gpu, &scene, &view)?;
        let world = &renderer.last()?.world;
        assert_eq!(world.moved(), &[moved]);
        assert_eq!((world.row_of(moved), world.revision(), world.rows()), (Some(0..6), revision, &buffer));
        renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert!(renderer.last()?.world.moved().is_empty());

        if let Content::MultiMesh(mesh) = &mut scene[moved].content {
            mesh.instances[1].transform.origin.y += 0.1;
        }
        renderer.load(&gpu, &scene, &view)?;
        assert_eq!(renderer.last()?.world.moved(), &[moved]);
        scene.remove(still);
        renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        let world = &renderer.last()?.world;
        assert_eq!(world.row_of(still), None);
        assert_eq!(world.row_of(moved), Some(0..6));
        assert_ne!(world.revision(), revision);
        // A new list may reuse the same allocation. Its revision still has to change.
        assert_eq!(world.rows(), &buffer);

        // Shrinking cannot leave a gap between the surfaces and passes of one node.
        let lists = renderer.rebuilds();
        scene[moved].transform.origin.x = 0.;
        let Content::MultiMesh(m) = &mut scene[moved].content else { unreachable!() };
        m.visible = Some(1);
        renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_eq!(renderer.rebuilds(), lists + 1);
        assert_eq!(renderer.last()?.world.row_of(moved), Some(0..3));
        Ok(())
    }

    #[test]
    fn assembly_rows_include_the_last_shadow_view_of_the_last_surface() -> Result<()> {
        let gpu = Gpu::headless()?;
        let mut graph = Graph::new(&gpu, 0)?;
        let mut renderer = renderer(&gpu)?;
        let mut scene = Scene::new();
        let view = View::default();
        let plain = Material::new(Unshaded::default());
        let mesh = Mesh::new(vec![face(plain.clone()), face(plain.clone())])?;
        let part = Part { mesh, instance: Instance::default() };
        let first = scene.add(Assembly::new(vec![part.clone(); 2])?);
        let direct = scene.add(Mesh::single(face(plain))?);
        let last = scene.add(Assembly::new(vec![part])?);
        for views in [3, 4] {
            if views == 4 {
                scene.add(Light { spot: Some(Spot { shadow: true, angle: 42., attenuation: 1. }), ..Light::default() });
            }
            renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            let world = &renderer.last()?.world;
            assert_eq!(world.row_of(direct), Some(0..1));
            assert_eq!(world.row_of(first), Some(1..1 + 4 * views));
            assert_eq!(world.row_of(last), Some(1 + 4 * views..1 + 6 * views));
            assert_eq!(world.moved(), &[first, last]);
        }
        Ok(())
    }

    #[test]
    fn leaving_a_cell_preserves_its_neighbours_rows_and_refills_the_hole() -> Result<()> {
        use crate::{DrawCell, StreamBudget};
        let gpu = Gpu::headless()?;
        if !gpu.features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE) {
            return Ok(());
        }
        let mut graph = Graph::new(&gpu, 0)?;
        let mut renderer = renderer(&gpu)?;
        let mut scene = Scene::new();
        let view = View::default();
        let material = Material::new(Unshaded::default());
        let single = Mesh::single(face(material.clone()))?;
        let mut two = material.clone();
        two.next_pass = Some(Arc::new(material.clone()));
        let mesh = Mesh::new(vec![face(two), face(material)])?;
        let cell = |name: &str| Some(DrawCell { name: name.into(), door: false });
        let first = scene.add(single.clone());
        scene.set_cell(first, cell("a"));
        let keep = scene.add(MultiMesh::new(mesh.clone(), vec![Instance::default(); 8]));
        scene.set_cell(keep, cell("b"));
        let part = Part { mesh, instance: Instance::default() };
        let assembly = scene.add(Assembly::new(vec![part; 2])?);
        scene.set_cell(assembly, cell("c"));
        let outside = scene.add(single.clone());
        renderer.load_cells(&gpu, StreamBudget::default())?;
        renderer.stream_cells(&gpu, &scene, &[&view], true)?;
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        let pipelines = gpu.pipelines_made();
        let draw = |r: &mut Renderer, graph: &mut Graph, scene: &Scene| -> Result<_> {
            r.draw(&gpu, graph, scene, &view)?.0.wait(&gpu)?;
            let report = r.streamed().unwrap();
            Ok((report.lists, report.list_total, report.rows))
        };
        assert_eq!(draw(&mut renderer, &mut graph, &scene)?, (4, 4, 26));
        let world = &renderer.last()?.world;
        let revision = world.revision();
        let rows = world.rows().clone();
        assert_eq!(world.row_of(outside), Some(0..1));
        assert_eq!(world.row_of(first), Some(1..2));
        assert_eq!(world.row_of(keep), Some(2..26));
        assert_eq!(world.row_of(assembly), Some(32..50));
        assert!(rows.usage().contains(BufferUsages::COPY_SRC));
        assert!(scene.remove(first));
        renderer.stream_cells(&gpu, &scene, &[&view], true)?;
        assert_eq!(draw(&mut renderer, &mut graph, &scene)?, (0, 3, 0));
        let world = &renderer.last()?.world;
        assert_ne!(world.revision(), revision);
        assert_eq!(world.row_of(first), None);
        assert_eq!(world.row_of(keep), Some(2..26));
        assert_eq!(world.row_of(assembly), Some(32..50));
        assert_eq!(world.rows(), &rows);
        // Alphabetically last, physically between the first two nodes.
        let added = scene.add(single);
        scene.set_cell(added, cell("z"));
        renderer.stream_cells(&gpu, &scene, &[&view], true)?;
        assert_eq!(draw(&mut renderer, &mut graph, &scene)?, (1, 4, 1));
        let world = &renderer.last()?.world;
        assert_eq!(world.row_of(added), Some(1..2));
        assert_eq!(world.row_of(assembly), Some(32..50));
        assert_eq!(world.row_of(keep), Some(2..26));
        assert_eq!(world.rows(), &rows);
        renderer.stream_cells(&gpu, &scene, &[&view], true)?;
        assert_eq!(draw(&mut renderer, &mut graph, &scene)?, (0, 4, 0));
        // A lamp adds a fourth reservation per assembly surface without
        // touching a direct row or an object's list.
        scene.add(Light { spot: Some(Spot { shadow: true, angle: 42., attenuation: 1. }), ..Light::default() });
        renderer.stream_cells(&gpu, &scene, &[&view], true)?;
        assert_eq!(draw(&mut renderer, &mut graph, &scene)?, (0, 4, 0));
        let world = &renderer.last()?.world;
        assert_eq!(world.row_of(assembly), Some(32..56));
        assert_eq!(world.row_of(added), Some(1..2));
        assert_eq!(gpu.pipelines_made(), pipelines);
        Ok(())
    }
}
