//! Sun maps have their own pixel sizes. These fixtures use one directly
//! visible triangle so the camera, either cascade and the spot cost are exact.
use agentengine_core::{Aabb, Basis, Color, Result, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{library::Standard, *};

fn view() -> View {
    let mut view = View { projection: Projection::Orthographic { height: 8. }, ..View::default() };
    view.environment.ambient = Color::WHITE;
    view.environment.ambient_energy = 0.25;
    view.environment.sun = Some(Directional::default());
    view.environment.shadows = Some(Shadows { distance: 40., split: 0.2, ..Default::default() });
    view
}

fn surface() -> Surface {
    Surface {
        positions: vec![Vec3::new(-0.5, -0.5, 0.), Vec3::new(0., 0.5, 0.), Vec3::new(0.5, -0.5, 0.)],
        material: Some(Material::new(Standard { albedo: Color::rgb(0.85, 0.4, 0.03), ..Default::default() })),
        ..Default::default()
    }
}

fn renderer(gpu: &Gpu, samples: u32) -> Result<Renderer> {
    Renderer::new(gpu, "", Quality { size: [64; 2], shadow_size: 128, samples, ..Default::default() })
}

#[test]
fn finer_than_the_camera_only_where_the_sun_needs_it() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    // The camera has 8 pixels per metre. The narrower texel in each sun
    // map gives about 9 and 3 per metre. At half a texel the first map
    // therefore needs the original mesh, even when the camera does not.
    let mesh = Mesh::single(Surface {
        indices: [0, 1, 2].repeat(4),
        lods: vec![Lod { pixels: 10., indices: vec![0, 1, 2] }],
        ..surface()
    })?;
    let caster = scene.add(mesh);
    scene[caster].transform.origin.z = -2.;
    scene.add(Light {
        range: 10.,
        spot: Some(Spot { shadow: true, angle: 45., attenuation: 1. }),
        ..Default::default()
    });
    for samples in [1, 4] {
        let mut renderer = renderer(&gpu, samples)?;
        let mut view = view();
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        let made = gpu.pipelines_made();
        let mut first: Option<Vec<u8>> = None;
        for (error, expected) in [(0., [1, 1]), (0.5, [4, 1]), (2., [1, 1]), (0., [1, 1])] {
            view.environment.shadows.as_mut().unwrap().error = error;
            let (frame, stats) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
            frame.wait(&gpu)?;
            assert_eq!(stats.visible, 1);
            assert_eq!(stats.sun_triangles, expected);
            assert_eq!(stats.shadow, expected.into_iter().sum::<u64>() + 1, "the spot keeps its mesh");
            let rgba = renderer.read_back(&gpu)?;
            assert!(rgba.chunks_exact(4).any(|p| p[0] > p[2]), "the camera sees the triangle");
            assert!(first.get_or_insert_with(|| rgba.clone()) == &rgba);
        }
        for error in [-0.1, 2.01, f32::NAN] {
            view.environment.shadows.as_mut().unwrap().error = error;
            let fault = view.check().unwrap_err();
            assert!(fault.cause.contains("shadow") && fault.fix.contains("0 to 2"));
        }
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn subtexel_copies_leave_a_thin_silhouette_and_the_original_rows() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let copies = [(0.01, 0.01), (0.2, 0.01), (0.01, 0.01), (0.01, 2.), (1., 1.)]
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| {
            let mut copy = Instance::default();
            copy.transform.origin = Vec3::new(i as f32 - 2., 0., -2.);
            copy.transform.basis = Basis::from_scale(Vec3::new(x, y, 1.));
            copy
        })
        .collect();
    let id = scene.add(MultiMesh::new(Mesh::single(surface())?, copies));
    scene[id].shadow = Shadow::Only;
    let mut view = view();
    let mut renderer = renderer(&gpu, 1)?;
    renderer.load(&gpu, &scene, &view)?;
    renderer.finish_loading();
    let made = gpu.pipelines_made();
    let mut draw = |scene: &Scene, view: &View| -> Result<_> {
        let (frame, stats) = renderer.draw(&gpu, &mut graph, scene, view)?;
        frame.wait(&gpu)?;
        assert_eq!(stats.visible, 0);
        Ok((stats.sun_triangles, stats.sun_draws))
    };
    assert_eq!(draw(&scene, &view)?, ([5, 5], [1, 1]));
    view.environment.shadows.as_mut().unwrap().error = 0.5;
    assert_eq!(draw(&scene, &view)?, ([3, 2], [2, 1]));
    scene[id].extra_cull_margin = 0.3;
    assert_eq!(draw(&scene, &view)?.0, [5, 5]);
    scene[id].extra_cull_margin = 0.;
    scene[id].bounds = Some(Aabb::new(Vec3::new(-3., -2., -3.), Vec3::new(6., 4., 2.)));
    assert_eq!(draw(&scene, &view)?.0, [5, 5]);
    scene[id].bounds = None;
    view.environment.shadows.as_mut().unwrap().split = 1.;
    assert_eq!(draw(&scene, &view)?.0, [2, 0]);
    view.environment.sun.as_mut().unwrap().layers = 2;
    assert_eq!(draw(&scene, &view)?.0, [0, 0]);
    view.environment.sun.as_mut().unwrap().layers = 1;
    scene[id].shadow = Shadow::Off;
    scene[id].visible = false;
    assert_eq!(draw(&scene, &view)?.0, [0, 0]);
    scene[id].visible = true;
    scene[id].shadow = Shadow::Only;
    view.environment.shadows = None;
    assert_eq!(draw(&scene, &view)?.0, [0, 0]);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}
