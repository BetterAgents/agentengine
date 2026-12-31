//! `contact.wgsl`: a shader of half the size that covers the picture and reads only the depth of the scene.
use agentengine_core::{Aabb, Color, Result, Transform3D, Vec2, Vec3};
use agentengine_gpu::{Gpu, Graph, wgpu};
use agentengine_render::{
    library::{Glass, Grade, GradientSky, Standard, cuboid, plane},
    *,
};

params! {struct Contact("contact"){radius:f32=0.5,strength:f32=1.,}}

/// A row of blocks on a floor before a sky, with contact shading.
fn blocks() -> Result<Scene> {
    let mut scene = Scene::new();
    let gray = Material::new(Standard { albedo: Color::rgb(0.6, 0.6, 0.6), ..Default::default() });
    scene.add(Node::from(plane(Vec2::new(30., 30.))?).material(gray.clone()));
    for i in 0..5 {
        let place = Vec3::new(i as f32 * 0.7 - 1.4, 0.4, i as f32 * -0.5);
        let node = Node::from(cuboid(Vec3::new(0.3, 0.8, 0.3))?).material(gray.clone());
        scene.add(node.at(Transform3D { origin: place, ..Transform3D::IDENTITY }));
    }
    let corners = [(-1., -1.), (3., -1.), (-1., 3.)].map(|(x, y)| Vec3::new(x, y, 0.));
    let whole = Mesh::single(Surface { positions: corners.into(), ..Surface::default() })?;
    scene.add(Node {
        bounds: Some(Aabb::new(Vec3::splat(-1e6), Vec3::splat(2e6))),
        priority: -1000,
        shadow: Shadow::Off,
        ..Node::from(whole).material(Material::new(Contact::default()))
    });
    Ok(scene)
}
fn view(projection: Projection, range: Range) -> View {
    let eye = Transform3D { origin: Vec3::new(1., 1.8, 3.5), ..Transform3D::IDENTITY };
    let environment = Environment {
        ambient_energy: 0.9,
        sky: Some(Material::new(GradientSky::default())),
        lens: Some(Material::new(Grade::default())),
        fog: Some(Fog { density: 0.5, begin: 2., end: 20., ..Default::default() }),
        range,
        ..Default::default()
    };
    View {
        camera: eye.looking_at(Vec3::new(0., 0.3, -1.), Vec3::UP).into(),
        projection,
        environment,
        ..Default::default()
    }
}
struct Eyes {
    gpu: Gpu,
    graph: Graph,
}
impl Eyes {
    fn draw(&mut self, scene: &Scene, view: &View, quality: Quality, skip: Option<&str>) -> Result<(Vec<u8>, usize)> {
        let mut renderer = Renderer::new(&self.gpu, std::env::temp_dir(), quality)?;
        renderer.skip = skip.map(str::to_owned);
        renderer.load(&self.gpu, scene, view)?;
        renderer.finish_loading();
        let made = renderer.pipeline_count();
        renderer.draw(&self.gpu, &mut self.graph, scene, view)?.0.wait(&self.gpu)?;
        assert_eq!(renderer.pipeline_count(), made);
        Ok((renderer.read_back(&self.gpu)?, made))
    }
}
fn most(a: &[u8], b: &[u8]) -> u8 {
    a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

/// Alone it darkens the resolved picture. With something else that blends, it darkens each sample before that.
#[test]
fn it_looks_the_same_over_samples_and_over_the_resolved_picture() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::headless()?;
    let mut eyes = Eyes { graph: Graph::new(&gpu, 0)?, gpu };
    let lens = [Projection::Perspective { fov_y: 50. }, Projection::Orthographic { height: 4. }];
    for (i, projection) in lens.into_iter().enumerate() {
        for range in [Range::Display, Range::Scene { tone: Tone::Agx, exposure: 0. }] {
            for samples in [1, 4] {
                let quality = Quality { size: [161, 91], samples, shadow_size: 64, ..Default::default() };
                let view = view(projection, range);
                let mut scene = blocks()?;
                let (alone, _) = eyes.draw(&scene, &view, quality, None)?;
                let (without, _) = eyes.draw(&scene, &view, quality, Some("contact"))?;
                assert!(most(&alone, &without) > 10, "{i} {range:?} {samples}: nothing is darker");
                // Glass that nobody can see.
                let glass =
                    Material::new(Glass { albedo: Color::new(1., 1., 1., 0.), unshaded: true, ..Default::default() });
                scene.add(Node::from(cuboid(Vec3::splat(0.5))?).material(glass));
                let (beside, _) = eyes.draw(&scene, &view, quality, None)?;
                let off = most(&alone, &beside);
                // Light has five bits for blue, and each sample is rounded to them once more.
                let blue = if range == Range::Display { 1 } else { 2 };
                let far = |(i, (a, b)): (usize, (&u8, &u8))| a.abs_diff(*b) > if i % 4 == 2 { blue } else { 1 };
                assert!(!alone.iter().zip(&beside).enumerate().any(far), "{i} {range:?} {samples}: off by {off}");
            }
        }
    }
    Ok(())
}

/// The steps at half the size take the mean of what `fs` works out in place.
#[test]
fn it_is_as_dark_as_in_place_at_any_size() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut eyes = Eyes { graph: Graph::new(&gpu, 0)?, gpu };
    let scene = blocks()?;
    let view = view(Projection::Perspective { fov_y: 50. }, Range::Display);
    for size in [[320, 180], [161, 91], [33, 21], [5, 3], [1, 7], [1, 1]] {
        let quality = Quality { size, shadow_size: 64, ..Default::default() };
        let (picture, _) = eyes.draw(&scene, &view, quality, None)?;
        let (exact, _) = eyes.draw(&scene, &view, Quality { exact: true, ..quality }, None)?;
        let mean = |p: &[u8]| p.iter().map(|v| f64::from(*v)).sum::<f64>() / p.len() as f64;
        let off = (mean(&picture) - mean(&exact)).abs();
        assert!(off < if size[0] > 100 { 0.3 } else { 4. }, "{size:?}: off by {off}");
    }
    Ok(())
}

/// The mean of how far two pictures are apart.
fn apart(a: &[u8], b: &[u8]) -> f64 {
    a.iter().zip(b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64
}

/// The depths of a parallel camera all lie close to one, where 16 bits are too few to tell a block from the floor. The
/// floor goes on past the upper edge, where looks outside of the picture must not make a wider rim than in place.
#[test]
fn a_parallel_camera_keeps_it_on_the_surface_it_belongs_to() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut eyes = Eyes { graph: Graph::new(&gpu, 0)?, gpu };
    let scene = blocks()?;
    for back in [0., 300.] {
        for samples in [1, 4] {
            let mut view = view(Projection::Orthographic { height: 4. }, Range::Display);
            view.environment.fog = None;
            let behind = view.camera.axes[2];
            (0..3).for_each(|i| view.camera.origin[i] += back * behind[i]);
            let quality = Quality { size: [320, 180], samples, shadow_size: 64, ..Default::default() };
            let (picture, _) = eyes.draw(&scene, &view, quality, None)?;
            let (without, _) = eyes.draw(&scene, &view, quality, Some("contact"))?;
            let (exact, _) = eyes.draw(&scene, &view, Quality { exact: true, ..quality }, None)?;
            let (off, all) = (apart(&picture, &exact), apart(&without, &exact));
            assert!(off < 0.45 * all, "{back} m back, {samples}: off by {off} of {all}");
        }
    }
    Ok(())
}

/// As with `sky.render_height`: the scene is drawn smaller than the window and enlarged.
#[test]
fn it_stays_in_place_in_an_enlarged_picture() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let scene = blocks()?;
    let view = view(Projection::Perspective { fov_y: 50. }, Range::Display);
    let [width, height] = [320, 180];
    let window = agentengine_gpu::texture(
        &gpu.device,
        "window",
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        wgpu::TextureFormat::Rgba8Unorm,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut draw = |size, exact, samples, skip: Option<&str>| -> Result<Vec<u8>> {
        let quality = Quality { size, samples, exact, shadow_size: 64, ..Default::default() };
        let mut renderer = Renderer::new(&gpu, std::env::temp_dir(), quality)?;
        renderer.skip = skip.map(str::to_owned);
        renderer.load(&gpu, &scene, &view)?;
        renderer.prepare_enlargement(&gpu)?;
        renderer.finish_loading();
        graph.begin(&gpu);
        renderer.record(&gpu, &mut graph, &scene, &view)?;
        renderer.enlarge(&gpu, &mut graph, &window.create_view(&Default::default()))?;
        Renderer::submit(&gpu, &mut graph)?.wait(&gpu)?;
        gpu.arrived(gpu.bring(&window)?)
    };
    // Two thirds, and an odd size.
    for size in [[213, 120], [161, 91]] {
        for samples in [1, 4] {
            let picture = draw(size, false, samples, None)?;
            let (exact, without) = (draw(size, true, samples, None)?, draw(size, false, samples, Some("contact"))?);
            let (off, all) = (apart(&picture, &exact), apart(&without, &exact));
            assert!(off < 0.65 * all, "{size:?}, {samples}: off by {off} of {all}");
        }
    }
    Ok(())
}
