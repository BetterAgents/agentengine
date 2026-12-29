//! Cell lighting can arrive after the visible materials. Preparing it does
//! not need another render target or a second set of scene buffers.
use agentengine_core::{Result, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    Air, Environment, Material, Mesh, Quality, Renderer, Scene, Smoothing, Surface, View, library,
};

#[test]
fn alternate_lighting_uses_the_loaded_registry_without_allocating_a_view() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let quality = Quality { size: [64, 64], samples: 1, shadow_size: 64, ..Default::default() };
    let mut renderer = Renderer::new(&gpu, "embedded shaders", quality)?;
    let mut scene = Scene::new();
    scene.add(Mesh::single(Surface {
        positions: vec![Vec3::new(-1., -1., -2.), Vec3::new(0., 1., -2.), Vec3::new(1., -1., -2.)],
        material: Some(Material::new(library::Standard::default())),
        ..Default::default()
    })?);
    let clear = View::default();
    let mist = View { environment: Environment { air: Some(Air::default()), ..Default::default() }, ..clear.clone() };
    let other = std::slice::from_ref(&mist.environment);
    assert!(renderer.load_cell_environments(&gpu, &clear, false, other).is_err());
    renderer.anticipate(&gpu, "empty_sky")?;
    renderer.load(&gpu, &scene, &clear)?;
    let views = renderer.view_allocations();
    renderer.load_cell_environments(&gpu, &clear, false, other)?;
    let ready = gpu.pipelines_made();
    renderer.load_cell_environments(&gpu, &clear, false, other)?;
    assert_eq!(renderer.view_allocations(), views);
    assert_eq!(gpu.pipelines_made(), ready);
    renderer.finish_loading();
    for (samples, smoothing) in [(1, Smoothing::Samples), (4, Smoothing::Best)] {
        renderer.set_smoothing(samples, smoothing);
        for view in [&mist, &clear] {
            renderer.draw(&gpu, &mut graph, &scene, view)?.0.wait(&gpu)?;
            assert_eq!(gpu.pipelines_made(), ready);
        }
    }
    Ok(())
}
