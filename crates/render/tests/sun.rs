//! Sun maps have their own pixel sizes. These fixtures use one directly
//! visible triangle so the camera, either cascade and the spot cost are exact.
#[path = "sun/ground.rs"]
mod ground;

use agentengine_core::{Basis, Color, Result, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Standard, cuboid},
    *,
};

fn view() -> View {
    let mut view = View { projection: Projection::Orthographic { height: 8. }, ..View::default() };
    view.environment.ambient = Color::WHITE;
    view.environment.ambient_energy = 0.25;
    view.environment.sun = Some(Directional::default());
    view.environment.shadows = Some(Shadows { distance: 40., split: 0.2, ..Default::default() });
    view
}

/// 16 pixels per metre instead of 8, for which the camera wants the full mesh of [`heavy`].
fn close() -> View {
    View { projection: Projection::Orthographic { height: 4. }, ..view() }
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
fn as_simple_as_each_map_allows_but_never_finer_than_the_camera() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    // The narrower texel in each sun map gives about 9 and 3 per metre. At
    // half a texel the first map therefore needs the original mesh and the
    // second does not. With 8 pixels per metre the camera does not either.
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
    let far = [(0., [1, 1]), (0.5, [1, 1]), (2., [1, 1]), (0., [1, 1])];
    let near = [(0., [4, 4]), (0.5, [4, 1]), (2., [1, 1]), (0., [4, 4])];
    for (samples, (mut view, own, counts)) in
        [1, 4].into_iter().flat_map(|n| [(view(), 1, far), (close(), 4, near)].map(|case| (n, case)))
    {
        let mut renderer = renderer(&gpu, samples)?;
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        let made = gpu.pipelines_made();
        let mut first: Option<Vec<u8>> = None;
        for (error, expected) in counts {
            view.environment.shadows.as_mut().unwrap().error = error;
            let (frame, stats) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
            frame.wait(&gpu)?;
            assert_eq!(stats.visible, own);
            assert_eq!(stats.sun_triangles, expected);
            assert_eq!(stats.shadow, expected.into_iter().sum::<u64>() + own, "the spot keeps its mesh");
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

/// One triangle and many without an area, so that a picture shows nothing of its detail but the counts do. A software
/// card would need minutes to paint the same triangle again and again.
fn repeated(times: usize) -> Vec<u32> {
    [vec![0, 1, 2], vec![0; 3 * (times - 1)]].concat()
}

fn heavy(times: usize) -> Result<Mesh> {
    Mesh::single(Surface {
        indices: repeated(times),
        lods: vec![Lod { pixels: 10., indices: vec![0, 1, 2] }],
        ..surface()
    })
}

fn copy(x: f32, scale: f32) -> Instance {
    let mut copy = Instance::default();
    copy.transform.origin = Vec3::new(x, 0., -2.);
    copy.transform.basis = Basis::from_scale(Vec3::splat(scale));
    copy
}

#[test]
fn a_copy_gets_the_detail_that_its_own_size_needs() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut view = close();
    view.environment.shadows.as_mut().unwrap().error = 0.5;
    // With 1024 triangles one small neighbour before or after the large copy costs less than a draw of its own, and two
    // cost more. With few triangles all take the detail of the largest.
    for ((times, apart, draws), turned) in
        [(4096, 4099, 3), (1024, 2050, 2), (4, 16, 1)].into_iter().flat_map(|case| [(case, false), (case, true)])
    {
        let copies = |large: f32| {
            let mut copies = vec![copy(-1.5, 0.1), copy(-1., 0.1), copy(0., large), copy(1.5, 0.1)];
            if turned {
                copies.reverse();
            }
            copies
        };
        let mut scene = Scene::new();
        let id = scene.add(MultiMesh::new(heavy(times)?, copies(4.)));
        let mut renderer = renderer(&gpu, 1)?;
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        for (large, triangles, draws) in [(4., apart, draws), (0.1, 4, 1), (4., apart, draws)] {
            let Content::MultiMesh(group) = &mut scene[id].content else { unreachable!() };
            group.instances = copies(large);
            let (frame, stats) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
            frame.wait(&gpu)?;
            assert_eq!(
                (stats.sun_triangles, stats.sun_draws),
                ([triangles; 2], [draws; 2]),
                "{times} at {large}, {turned}"
            );
        }
        // The node counts as well, and so does the detail that it asks for.
        let Content::MultiMesh(group) = &mut scene[id].content else { unreachable!() };
        group.instances = copies(0.1);
        for (scale, bias, triangles) in [(1., 40., times as u64 * 4), (40., 1., times as u64 * 4), (1., 1., 4)] {
            scene[id].transform.basis = Basis::from_scale(Vec3::new(scale, scale, 1.));
            scene[id].lod_bias = bias;
            view.environment.cull_instances = false;
            let (frame, stats) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
            frame.wait(&gpu)?;
            assert_eq!(stats.sun_triangles, [triangles; 2], "{times} at {scale} and {bias}");
        }
    }
    Ok(())
}

/// Each brick is smaller than a texel. To leave them out would let the sun through a wall.
#[test]
fn small_things_together_keep_their_shadow() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let clay = Material::new(Standard { albedo: Color::rgb(0.6, 0.5, 0.4), ..Default::default() });
    let brick = cuboid(Vec3::splat(0.1))?;
    let copies = (0..400).map(|i| {
        let mut copy = Instance::default();
        copy.transform.origin = Vec3::new(0.1 * (i % 20) as f32 - 1., 0.1 * (i / 20) as f32 - 1., 1.);
        copy
    });
    let wall = scene.add(Node::from(MultiMesh::new(brick, copies.collect())).material(clay.clone()));
    scene[wall].shadow = Shadow::Only;
    let floor = scene.add(Node::from(cuboid(Vec3::new(8., 8., 0.1))?).material(clay));
    scene[floor].transform.origin.z = -1.;
    let mut view = view();
    view.camera.origin[2] = 4.;
    // About a third of a metre for each texel.
    view.environment.shadows.as_mut().unwrap().split = 1e-3;
    let mut renderer = renderer(&gpu, 1)?;
    renderer.load(&gpu, &scene, &view)?;
    let mut pictures = vec![];
    for error in [0., 0.5, 2.] {
        view.environment.shadows.as_mut().unwrap().error = error;
        renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        pictures.push(renderer.read_back(&gpu)?);
    }
    scene[wall].visible = false;
    renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
    let lit = renderer.read_back(&gpu)?;
    assert!(pictures[0].iter().zip(&lit).filter(|(a, b)| a.abs_diff(**b) > 20).count() > 300, "the wall has a shadow");
    assert!(pictures[1] == pictures[0] && pictures[2] == pictures[0]);
    Ok(())
}

/// A group in a cell keeps its old copies until the new ones are on the card.
#[test]
fn copies_that_arrive_later_get_their_own_detail() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut view = close();
    view.environment.shadows.as_mut().unwrap().error = 0.5;
    let mut scene = Scene::new();
    let id = scene.add(MultiMesh::new(heavy(1024)?, vec![copy(-1.5, 0.1), copy(-1., 0.1)]));
    scene.set_cell(id, Some(DrawCell { name: "0_0".into(), door: false }));
    let mut renderer = renderer(&gpu, 1)?;
    renderer.load_cells(&gpu, StreamBudget { per_picture: 128, ..Default::default() })?;
    assert!(renderer.stream_cells(&gpu, &scene, &[&view], true)?);
    renderer.load(&gpu, &scene, &view)?;
    renderer.finish_loading();
    let mut count = |renderer: &mut Renderer, scene: &Scene| -> Result<_> {
        let (frame, stats) = renderer.draw(&gpu, &mut graph, scene, &view)?;
        frame.wait(&gpu)?;
        Ok(stats.sun_triangles)
    };
    assert_eq!(count(&mut renderer, &scene)?, [2; 2]);
    // As many as before but larger, more, and fewer.
    let few = |scale: f32| (0..8).map(|i| copy(0.2 * i as f32 - 1., scale)).collect::<Vec<_>>();
    let more = few(0.1).into_iter().chain([copy(1.5, 4.)]).collect();
    let mut before = 2;
    for (step, (copies, after)) in [(few(4.), 8192), (more, 1032), (few(0.1), 8)].into_iter().enumerate() {
        let Content::MultiMesh(group) = &mut scene[id].content else { unreachable!() };
        group.instances = copies;
        // Another cell enters at the same time.
        let near = scene.add(MultiMesh::new(heavy(1)?, vec![copy(1000., 1.)]));
        scene.set_cell(near, Some(DrawCell { name: format!("near{step}").into(), door: true }));
        for _ in 0..20 {
            let ready = renderer.stream_cells(&gpu, &scene, &[&view], false)?;
            let found = count(&mut renderer, &scene)?;
            assert_eq!(found, [if ready { after } else { before }; 2]);
        }
        assert!(renderer.stream_cells(&gpu, &scene, &[&view], true)?);
        assert_eq!(count(&mut renderer, &scene)?, [after; 2]);
        before = after;
    }
    Ok(())
}

/// To allow an error saves triangles or changes nothing. It never costs any, however small the picture is.
#[test]
fn an_error_never_adds_triangles() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let lod = |pixels: f32, times: usize| Lod { pixels, indices: repeated(times) };
    let mut scene = Scene::new();
    // The third has more triangles than the one before it.
    let lods = vec![lod(100., 700), lod(30., 200), lod(15., 400), lod(4., 1)];
    let mesh = Mesh::single(Surface { indices: repeated(1500), lods, ..surface() })?;
    let copies = |z: f32| {
        let copy = |i: i32| {
            let mut copy = copy(0.4 * i as f32 - 1.2, [0.1, 1., 0.3, 5., 0.02, 2., 0.1][i as usize]);
            copy.transform.origin.z = z;
            copy
        };
        (0..7).map(copy).collect::<Vec<_>>()
    };
    for z in [-2., -12., -30.] {
        scene.add(MultiMesh::new(mesh.clone(), copies(z)));
        let single = scene.add(mesh.clone());
        scene[single].transform.origin.z = z;
    }
    let mut saved = [0; 2];
    for size in [16, 64, 512] {
        let quality = Quality { size: [size; 2], shadow_size: 256, samples: 1, ..Default::default() };
        let mut renderer = Renderer::new(&gpu, "", quality)?;
        for projection in [
            Projection::Orthographic { height: 4. },
            Projection::Orthographic { height: 40. },
            View::default().projection,
        ] {
            for split in [0.05, 0.4] {
                let mut view = View { projection, ..view() };
                let mut before = [0; 2];
                for error in [0., 0.1, 0.5, 2.] {
                    let shadows = view.environment.shadows.as_mut().unwrap();
                    (shadows.split, shadows.error) = (split, error);
                    let (frame, stats) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
                    frame.wait(&gpu)?;
                    if error == 0. {
                        before = stats.sun_triangles;
                    }
                    for map in 0..2 {
                        let (now, most) = (stats.sun_triangles[map], before[map]);
                        assert!(
                            now <= most,
                            "map {map}: {now} over {most} with {error} at {size}, {split}, {projection:?}"
                        );
                        saved[map] += most - now;
                    }
                }
            }
        }
    }
    assert!(saved.iter().all(|&n| n > 10_000), "{saved:?}");
    Ok(())
}
