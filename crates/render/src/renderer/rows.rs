//! What passes that keep the previous picture may rely on about the draw lists.
use crate::NodeId;
use agentengine_gpu::wgpu::Buffer;
use std::ops::Range;

// The passes that need the index are optional. Binding the buffer alone never builds it.
#[allow(dead_code)]
pub(super) trait Rows {
    /// Instance in include/frame.wgsl, in the floating coordinates of this view.
    fn rows(&self) -> &Buffer;
    /// All rows reserved for this node, including its surfaces and further passes.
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
}
