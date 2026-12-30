//! Headless checks of the second drawing and its input, including the first pixel below a hit.
use agentengine_core::{Basis, Color, Result, Transform3D, Vec2, Vec3, Vec4};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Glass, Grade, GradientSky, Standard, Unshaded, cuboid, sphere},
    *,
};

const W: usize = 240;
const H: usize = 160;

fn at(x: f32, y: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, y, z), ..Transform3D::IDENTITY }
}

fn quality(samples: u32) -> Quality {
    Quality { size: [W as u32, H as u32], samples, shadow_size: 64, ..Default::default() }
}

fn camera(fine: bool) -> View {
    let mut view = View {
        camera: at(0., 1., 4.).into(),
        projection: Projection::Perspective { fov_y: 60. },
        ..Default::default()
    };
    view.environment.mirrors = Some(Mirrors { screen: true, fine, ..Default::default() });
    view
}

fn floor() -> Result<(Scene, NodeId, NodeId)> {
    let mut scene = Scene::new();
    let mut metal = Material::new(Standard { metallic: 1., roughness: 0.06, ..Default::default() });
    metal.polish = true;
    let floor = scene.add(Node::from(cuboid(Vec3::new(10., 0.2, 12.))?).material(metal).at(at(0., -0.1, 0.)));
    let red = Material::new(Unshaded { albedo: Color::rgb(1., 0., 0.) });
    let post = scene.add(Node::from(cuboid(Vec3::new(0.84, 1.6, 0.4))?).material(red).at(at(0., 0.8, 0.)));
    Ok((scene, floor, post))
}

fn draw(gpu: &Gpu, graph: &mut Graph, r: &mut Renderer, scene: &Scene, view: &View, skip: bool) -> Result<Vec<u8>> {
    r.skip = skip.then(|| "polish".into());
    r.draw(gpu, graph, scene, view)?.0.wait(gpu)?;
    r.read_back(gpu)
}

fn changed(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a != b).count()
}

#[test]
fn a_post_touches_the_reflection_and_a_miss_keeps_every_sample() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let (mut scene, floor, post) = floor()?;
        let view = camera(false);
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        r.load(&gpu, &scene, &view)?;
        let mut linear = view.clone();
        linear.environment.range = Range::Scene { tone: Tone::Neutral, exposure: -1. };
        r.load(&gpu, &scene, &linear)?;
        r.finish_loading();
        let ready = gpu.pipelines_made();
        let first = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        assert!(r.polish().is_none());
        let reflected = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.recorded_samples()?, samples);
        assert_eq!(r.polish(), Some(PolishReport { draws: 1, triangles: 12, levels: 6, fine: false }));
        let red = |a: &[u8], y: usize| a[(y * W + W / 2) * 4];
        let foot = (0..H).rfind(|&y| red(&first, y) >= 128).expect("the post");
        assert!((115..=117).contains(&foot), "foot at {foot}");
        let line = (foot + 1..foot + 16).map(|y| red(&reflected, y)).collect::<Vec<_>>();
        assert!(line[0] > 48 && line[1..].iter().all(|r| *r > 168), "gap below the post at {samples}x: {line:?}");
        assert!(changed(&first, &reflected) > 400);
        assert_eq!(&first[..4 * W * (foot - 1)], &reflected[..4 * W * (foot - 1)]);
        // Remove exposure when reading the scene. The lens will apply it again after the reflection.
        for exposure in [-2., 0., 1.] {
            linear.environment.range = Range::Scene { tone: Tone::Neutral, exposure };
            let light = draw(&gpu, &mut graph, &mut r, &scene, &linear, false)?;
            let object = red(&light, foot - 9);
            let image = red(&light, foot + 9);
            assert!(object > 80 && object.abs_diff(image) <= 12, "{samples}x {exposure}: {object} vs {image}");
        }
        // A post moving behind the eye cannot leave data in the next picture.
        scene[post].transform.origin.z = 7.;
        let empty = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let miss = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert!(r.polish().is_some());
        assert_eq!(changed(&empty, &miss), 0);
        scene[post].transform.origin.z = 0.;
        let back = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(changed(&reflected, &back), 0);
        let material = scene[floor].material_override.clone().unwrap();
        let mut brightness = vec![];
        for roughness in [0.12, 0.32, 0.4, 0.78] {
            material.edit(|p: &mut Standard| p.roughness = roughness)?;
            let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
            brightness.push(red(&image, foot + 9));
            if roughness >= 0.4 {
                let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
                assert_eq!(changed(&plain, &image), 0);
            }
        }
        assert!(brightness[0] > brightness[1] && brightness[1] > brightness[2], "{brightness:?}");
        assert_eq!(gpu.pipelines_made(), ready);
    }
    Ok(())
}

#[test]
fn the_reflection_tracks_a_turned_eye_and_parallel_rays() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, _, post) = floor()?;
    scene[post].transform.origin.x = 1.1;
    let mut view = camera(true);
    view.camera = at(0., 2., 5.).looking_at(Vec3::new(0., 0.35, 0.), Vec3::UP).into();
    view.projection = Projection::Orthographic { height: 4. };
    let mut r = Renderer::new(&gpu, "", quality(4))?;
    r.load(&gpu, &scene, &view)?;
    let mut bright = view.clone();
    bright.environment.range = Range::Scene { tone: Tone::Agx, exposure: 0.3 };
    bright.environment.lens = Some(Material::new(Grade::default()));
    bright.environment.sky = Some(Material::new(GradientSky::default()));
    bright.environment.reflection = true;
    r.load(&gpu, &scene, &bright)?;
    r.finish_loading();
    let ready = gpu.pipelines_made();
    let first = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
    let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert!(r.polish().unwrap().fine);
    // The centre of the post is 44 pixels to the right of centre, also in the mirror.
    for (picture, row) in [(&first, 74), (&image, 115)] {
        let red = (0..W).filter(|x| picture[4 * (W * row + x)] > 170).collect::<Vec<_>>();
        assert!(red.len() >= 30 && red.len() <= 36, "{row}: {red:?}");
        assert!((163..=165).contains(&red[red.len() / 2]), "{row}: {red:?}");
    }
    let mut pans = vec![];
    for x in [-1.2, -0.2, 0.8, -1.2] {
        bright.camera = at(x, 1.8, 4.4).looking_at(Vec3::new(0.6, 0.3, 0.), Vec3::UP).into();
        bright.projection = Projection::Perspective { fov_y: 53. }.part([320., 200.], [24., 18.], [240., 160.]);
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &bright, true)?;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &bright, false)?;
        assert!(changed(&image, &plain) > 200);
        pans.push(image);
    }
    assert!(changed(&pans[0], &pans[1]) > 500);
    assert_eq!(changed(&pans[0], &pans[3]), 0);
    bright.environment.background_energy = 0.;
    let dark = draw(&gpu, &mut graph, &mut r, &scene, &bright, false)?;
    assert!(r.polish().is_none());
    assert_eq!(changed(&dark, &draw(&gpu, &mut graph, &mut r, &scene, &bright, true)?), 0);
    assert_eq!(gpu.pipelines_made(), ready);
    Ok(())
}

#[test]
fn a_ray_towards_the_near_plane_cannot_find_the_wall_it_left() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let mut wall = Material::new(Standard { roughness: 0.1, metallic: 0.8, ..Default::default() });
    wall.polish = true;
    scene.add(Node::from(cuboid(Vec3::new(12., 12., 0.1))?).material(wall));
    let mut view = camera(false);
    view.environment.sky = Some(Material::new(GradientSky::default()));
    view.environment.reflection = true;
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    for near in [0.0001, 0.5, 3.94] {
        view.near = near;
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert!(r.polish().is_some() && image.chunks_exact(4).any(|p| p[0] > 0));
        assert_eq!(changed(&plain, &image), 0, "near {near}");
    }
    Ok(())
}

#[test]
fn only_marked_solids_need_another_pipeline_and_an_edit_cannot_compile_it_in_play() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, floor, _) = floor()?;
    let mut glass = Material::new(Glass::default());
    glass.polish = true;
    scene.add(Node::from(cuboid(Vec3::splat(0.3))?).material(glass).at(at(-1., 1., 0.)));
    let view = camera(false);
    let mut off = view.clone();
    off.environment.mirrors = None;
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    let set = |scene: &mut Scene, enabled| scene[floor].material_override.as_mut().unwrap().polish = enabled;
    let marked = draw(&gpu, &mut graph, &mut r, &scene, &off, false)?;
    assert!(r.polish().is_none() && !r.costs().iter().any(|name| name == "polish"));
    set(&mut scene, false);
    let unmarked = draw(&gpu, &mut graph, &mut r, &scene, &off, false)?;
    assert_eq!(changed(&marked, &unmarked), 0);
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let original = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert!(r.polish().is_none());
    set(&mut scene, true);
    for _ in 0..2 {
        let fault = r.record(&gpu, &mut graph, &scene, &view).unwrap_err();
        assert!(fault.cause.contains("standard") && fault.fix.contains("finish_loading"), "{fault}");
    }
    set(&mut scene, false);
    let restored = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert_eq!(changed(&original, &restored), 0);
    assert!(r.polish().is_none());
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

params! { struct Coverage("polish_coverage") { nudge: f32 = 0. } }

#[test]
fn the_second_draw_covers_exactly_the_first_samples_and_rejects_an_offset() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let folder = std::env::temp_dir().join(format!("agentengine-polish-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let file = folder.join("polish_coverage.wgsl");
    std::fs::write(
        &file,
        r#"//! pass=opaque blend=none cull=back depth=write shadow=shared
#include "include/spatial.wgsl"
#include "include/polish.wgsl"
const FOG = false;
struct Material { nudge: f32, }
@group(1) @binding(0) var<storage, read> materials: array<Material>;
@vertex fn vs(in: VertexIn) -> @builtin(position) vec4f {
    load_vertex(in);
    VERTEX.y += VERTEX.x * VERTEX.z * 0.023;
    place_vertex();
    var clip = clip_position();
    if POLISH { clip.z += materials[MATERIAL].nudge * clip.w; }
    return clip;
}
@fragment fn fs() -> @location(0) vec4f {
    if POLISH { return vec4f(0.0, 1.0, 0.0, 1.0); }
    return vec4f(1.0, 0.0, 0.0, 1.0);
}
"#,
    )?;
    let mut shaders = Shaders::default();
    shaders.load::<Coverage>(&folder)?;
    let mut view = camera(false);
    view.camera = at(1.3, 1.5, 5.).looking_at(Vec3::ZERO, Vec3::UP).into();
    for samples in [1, 4] {
        let mut scene = Scene::new();
        let mut tile = Material::new(Coverage::default());
        tile.polish = true;
        scene.add(Node::from(cuboid(Vec3::new(5., 0.2, 5.))?).material(tile.clone()));
        let quality = quality(samples);
        let mut r = Renderer::new(&gpu, &folder, quality)?;
        r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes: vec![(&scene, &view)] }])?;
        r.finish_loading();
        let ready = gpu.pipelines_made();
        let first = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let both = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.recorded_samples()?, samples);
        let mut covered = 0;
        let mut partial = 0;
        for (i, (a, b)) in first.chunks_exact(4).zip(both.chunks_exact(4)).enumerate() {
            assert_eq!(b, &[0, a[0], 0, a[3]], "coverage at {},{} with {samples} samples", i % W, i / W);
            covered += usize::from(a[0] > 0);
            partial += usize::from(a[0] > 0 && a[0] < 255);
        }
        assert!(covered > 5000 && covered < W * H / 2, "{samples}x: {covered}");
        assert!(samples == 1 || partial > 50, "{samples}x: {partial}");
        // Move only the second drawing towards the camera. A greater-or-equal comparison would paint it.
        tile.edit(|p: &mut Coverage| p.nudge = 0.001)?;
        let offset = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(changed(&first, &offset), 0);
        assert_eq!(gpu.pipelines_made(), ready);
    }
    std::fs::remove_file(file)?;
    std::fs::remove_dir(folder)?;
    Ok(())
}

#[test]
fn two_views_keep_their_own_materials_and_pictures_across_reload_and_edits() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, floor, _) = floor()?;
    let view = camera(false);
    let mut other = camera(true);
    other.camera = at(1.6, 1.5, 3.5).looking_at(Vec3::new(0., 0.3, 0.), Vec3::UP).into();
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    r.load(&gpu, &scene, &view)?;
    r.load(&gpu, &scene, &other)?;
    r.reload(&gpu, &scene, &view)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
    let first = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    let second = draw(&gpu, &mut graph, &mut r, &scene, &other, false)?;
    assert!(changed(&first, &plain) > 400 && changed(&first, &second) > 1000);

    r.record(&gpu, &mut graph, &scene, &view)?;
    let saved = r.output()?;
    assert!(!r.polish().unwrap().fine);
    r.record(&gpu, &mut graph, &scene, &other)?;
    assert!(r.polish().unwrap().fine);
    graph.submit(&gpu)?.wait(&gpu)?;
    let mut earlier = gpu.arrived(gpu.bring(saved.texture())?)?;
    // Opaque targets leave the output alpha unspecified. Apply read_back's convention.
    earlier.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    assert_eq!(changed(&first, &earlier), 0);
    assert_eq!(changed(&second, &r.read_back(&gpu)?), 0);

    for enabled in [false, true, false] {
        scene[floor].material_override.as_mut().unwrap().polish = enabled;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.polish().is_some(), enabled);
        assert_eq!(changed(&image, if enabled { &first } else { &plain }), 0);
    }
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn a_later_cell_can_supply_the_first_polished_floor_at_either_sample_count() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    let (mut scene, floor, post) = floor()?;
    let mut view = camera(false);
    view.layers = 1;
    scene[post].layers = 1;
    scene[floor].layers = 2;
    scene.set_cell(floor, Some(DrawCell { name: "floor".into(), door: false }));
    r.load_cells(&gpu, StreamBudget::default())?;
    r.anticipate(&gpu, "standard")?;
    assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
    r.load(&gpu, &scene, &view)?;
    r.load_cell_targets(&gpu, &view, false)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert!(r.polish().is_none());
    scene[floor].layers = 1;
    for samples in [1, 4] {
        r.set_quality(quality(samples));
        assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.polish().unwrap().draws, 1);
        assert!(changed(&image, &plain) > 400);
    }
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn a_ribbed_wall_keeps_its_colour_across_depth_changes() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, floor, post) = floor()?;
    let red = scene[post].material_override.clone().unwrap();
    scene.remove(post);
    let metal = scene[floor].material_override.clone().unwrap();
    metal.edit(|p: &mut Standard| p.roughness = 0.13)?;
    scene.add(Node::from(cuboid(Vec3::new(14., 5.6, 0.18))?).material(red.clone()).at(at(0., 2.8, -4.8)));
    for i in -9..=9 {
        let x = 0.53 * i as f32;
        scene.add(Node::from(cuboid(Vec3::new(0.17, 4.6, 0.45))?).material(red.clone()).at(at(x, 2.3, -4.49)));
    }
    let mut view = camera(false);
    view.camera = at(0.64, 1.23, 5.5).looking_at(Vec3::new(0., -0.18, -3.), Vec3::UP).into();
    view.projection = Projection::Perspective { fov_y: 48. };
    for samples in [1, 4] {
        let mut r = Renderer::new(&gpu, "", Quality { size: [480, 320], ..quality(samples) })?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        // Every ray in this part of the floor reaches the red wall or one of its red ribs.
        let mut gaps = 0;
        assert_eq!(r.recorded_samples()?, samples);
        for row in 168..222 {
            for column in 110..370 {
                let at = 4 * (row * 480 + column);
                assert!(plain[at] < 10, "unpolished floor at {column},{row}");
                gaps += usize::from(image[at] < 160);
            }
        }
        // Allow a few different sample locations among the 14,040 pixels.
        assert!(gaps <= 6, "{gaps} dark gaps at {samples}x");
    }
    Ok(())
}

#[test]
fn a_near_object_that_hides_a_hit_never_paints_its_own_colour_on_the_floor() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, floor, _) = floor()?;
    let metal = scene[floor].material_override.clone().unwrap();
    let blue = Material::new(Unshaded { albedo: Color::rgb(0., 0., 1.) });
    let screen = scene.add(Node::from(cuboid(Vec3::new(1.05, 0.82, 0.13))?).material(blue).at(at(1.8, 1., 2.6)));
    for (samples, fine) in [(1, false), (4, false), (1, true), (4, true)] {
        let mut view = camera(fine);
        view.environment.sky = Some(Material::new(GradientSky::default()));
        view.environment.reflection = true;
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        for roughness in [0.13, 0.32] {
            metal.edit(|p: &mut Standard| p.roughness = roughness)?;
            let open = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
            // First the blue panel is nearer than the floor pixels whose rays point away
            // from it. Then it lies between them and the post. The rays pass under the panel
            // but the camera sees blue in place of the hit. Both must keep the original sky.
            for (z, first_row) in [(2.6, 128), (1., 137)] {
                scene[screen].transform = at(0., 1., z);
                let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
                let hidden = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
                assert_eq!(r.recorded_samples()?, samples);
                let source = 4 * (W * 95 + W / 2);
                assert!(open[source] > 200 && hidden[source + 2] > 200);
                for y in first_row..143 {
                    for x in 114..126 {
                        let p = 4 * (W * y + x);
                        assert!(open[p] > plain[p].saturating_add(20), "no red post at {x},{y}");
                        assert_eq!(
                            &plain[p..p + 4],
                            &hidden[p..p + 4],
                            "foreground leak at {x},{y} with panel at {z}, {samples}x, {roughness}, fine={fine}"
                        );
                    }
                }
            }
            scene[screen].transform = at(1.8, 1., 2.6);
            let back = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
            assert_eq!(changed(&open, &back), 0);
        }
    }
    Ok(())
}

/// The lamp hangs far in front of the wall, and its own mirror image lies below the picture. So the floor shows only the
/// wall. The blurred levels of the picture have the light of the lamp all around it.
#[test]
fn a_lamp_does_not_glow_in_the_reflection_of_the_wall_behind_it() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let mut stone = Material::new(Standard { metallic: 0.3, roughness: 0.16, ..Default::default() });
    stone.polish = true;
    scene.add(Node::from(cuboid(Vec3::new(10., 0.2, 14.))?).material(stone).at(at(0., -0.1, 0.)));
    let shine = |light, emission_energy| {
        let emission = Color::rgb(light, light, light);
        Material::new(Standard { albedo: Color::BLACK, emission, emission_energy, ..Default::default() })
    };
    scene.add(Node::from(cuboid(Vec3::new(10., 4., 0.2))?).material(shine(0.5, 1.)).at(at(0., 2., -6.5)));
    let lamp = at(0.6, 1.95, -4.4);
    let ball = scene.add(Node::from(sphere(0.12, 16)?).material(shine(1., 9.)).at(lamp));
    for (samples, fine) in [(1, false), (4, false), (1, true)] {
        let mut view = camera(fine);
        view.camera = at(0.46, 1.47, 1.2).looking_at(Vec3::new(0.1, 1.2, -2.9), Vec3::UP).into();
        view.projection = Projection::Perspective { fov_y: 51. };
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        scene[ball].transform = lamp;
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let lit = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        scene[ball].transform = at(0.6, 1.95, 4.);
        let wall = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        // The foot of the wall is above row 105. All below it is floor.
        let floor = (4 * W * 110..4 * W * H).step_by(4);
        let reflected = floor.clone().filter(|&p| wall[p] > plain[p] + 4).count();
        assert!(reflected > 5000, "{samples}x: the wall is in {reflected} pixels");
        let glows = floor.clone().map(|p| lit[p].saturating_sub(wall[p])).max().unwrap();
        assert!(glows <= 2, "{samples}x, fine={fine}: the floor is brighter by {glows} around the hidden wall");
        // Only what the lamp hides falls back to the first drawing.
        let hidden = floor.filter(|&p| lit[p] + 2 < wall[p]).count();
        assert!((4..150).contains(&hidden), "{samples}x, fine={fine}: {hidden} pixels are hidden");
    }
    Ok(())
}

fn room_floor(wall_material: Material) -> Result<(Scene, View, NodeId, NodeId)> {
    let (mut scene, floor, post) = floor()?;
    scene[floor].layers = 2;
    scene[post].layers = 2;
    let wall = scene.add(Node::from(cuboid(Vec3::new(12., 8., 0.2))?).at(at(0., 2., -5.1)).material(wall_material));
    scene[wall].layers = 1;
    let mut view = camera(true);
    view.layers = 2;
    view.environment.mirror_layers = Some(1);
    view.environment.mirrors.as_mut().unwrap().rooms.push(RoomMirror {
        key: 91,
        bounds: [[-6., -1., -5.], [6., 6., 5.]],
        eye: [0., 1.4, -1.3],
        soft: 0.18,
    });
    Ok((scene, view, floor, post))
}

#[test]
fn a_room_only_wall_does_not_preload_a_screen_reflection_for_the_camera() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut wall = Material::new(Standard::default());
    wall.polish = true;
    let (mut scene, view, floor, _) = room_floor(wall)?;
    scene[floor].material_override.as_mut().unwrap().polish = false;
    let shaders = Shaders::default();
    let quality = quality(1);
    let mut r = Renderer::new(&gpu, "", quality)?;
    r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes: vec![(&scene, &view)] }])?;
    r.finish_loading();
    let loaded = gpu.pipelines_made();
    draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert_eq!(r.mirrors().unwrap().captured, 1);
    assert!(r.polish().is_none());
    scene[floor].material_override.as_mut().unwrap().polish = true;
    let fault = r.record(&gpu, &mut graph, &scene, &view).unwrap_err();
    assert!(fault.cause.contains("Unloaded screen reflection") && fault.cause.contains("standard"), "{fault}");
    assert_eq!(gpu.pipelines_made(), loaded);
    Ok(())
}

#[test]
fn a_view_of_only_mist_can_follow_a_polished_floor_at_preload() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (scene, _, _) = floor()?;
    let view = camera(false);
    let empty = Scene::new();
    let mut mist = View::default();
    // No sky or lens that would add a material to the empty scene.
    mist.environment.background = Color::TRANSPARENT;
    mist.environment.air = Some(Air::default());
    mist.environment.cloud_shadows = true;
    let shaders = Shaders::default();
    let quality = quality(1);
    let mut r = Renderer::new(&gpu, "", quality)?;
    let scenes = vec![(&scene, &view), (&empty, &mist)];
    r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes }])?;
    r.finish_loading();
    let loaded = gpu.pipelines_made();
    draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert_eq!(r.polish().unwrap().draws, 1);
    draw(&gpu, &mut graph, &mut r, &empty, &mist, false)?;
    assert!(r.polish().is_none());
    assert!(r.cloud_shadows().is_some());
    assert_eq!(gpu.pipelines_made(), loaded);
    Ok(())
}

#[test]
fn a_loaded_floor_shares_its_reflection_with_and_without_motion() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (scene, _, _) = floor()?;
    let empty = Scene::new();
    for samples in [1, 4] {
        let mut view = camera(true);
        view.environment.vectors = Some(Default::default());
        let mut sky = View::default();
        sky.environment.vectors = Some(Default::default());
        let quality = quality(samples);
        let mut r = Renderer::new(&gpu, "", quality)?;
        let shaders = Shaders::default();
        let scenes = vec![(&scene, &view), (&empty, &sky)];
        r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes }])?;
        r.load_cell_targets(&gpu, &view, false)?;
        r.finish_loading();
        let loaded = gpu.pipelines_made();
        draw(&gpu, &mut graph, &mut r, &empty, &sky, false)?;
        assert!(r.motion_report().is_some());
        assert!(r.polish().is_none());
        let first = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.recorded_samples()?, samples);
        assert!(r.motion_report().is_some());
        assert_eq!(r.polish().unwrap().draws, 1);
        view.environment.vectors = None;
        let next = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.recorded_samples()?, samples);
        assert!(r.motion_report().is_none());
        assert_eq!(r.polish().unwrap().draws, 1);
        assert_eq!(changed(&first, &next), 0);
        assert_eq!(gpu.pipelines_made(), loaded);
    }
    Ok(())
}

#[test]
fn a_screen_hit_fades_into_the_room_and_a_miss_leaves_the_room_intact() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        // Only the room sees blue. Only the camera sees red. There is no sky.
        let blue = Material::new(Unshaded { albedo: Color::rgb(0., 0., 1.) });
        let (mut scene, view, floor, post) = room_floor(blue)?;
        let metal = scene[floor].material_override.clone().unwrap();
        let shaders = Shaders::default();
        let quality = quality(samples);
        let mut r = Renderer::new(&gpu, "", quality)?;
        r.preload_with(&gpu, &[Preload { shaders: &shaders, quality, scenes: vec![(&scene, &view)] }])?;
        r.finish_loading();
        let loaded = gpu.pipelines_made();
        let pixel = |p: &[u8]| {
            let i = 4 * (W * 127 + W / 2);
            [p[i], p[i + 2]]
        };
        let room = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        assert_eq!(r.recorded_samples()?, samples);
        let report = r.mirrors().unwrap();
        assert_eq!((report.rooms, report.captured), (1, 1));
        let [red, blue] = pixel(&room);
        assert!(red < 10 && blue > 160, "{red} {blue}");
        let mut colors = vec![];
        for roughness in [0.1, 0.325, 0.4] {
            metal.edit(|p: &mut Standard| p.roughness = roughness)?;
            let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
            assert_eq!(r.polish().unwrap().draws, 1);
            assert_eq!(r.mirrors().unwrap().captured, 0);
            colors.push(pixel(&image));
            if roughness == 0.4 {
                let untouched = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
                assert_eq!(changed(&image, &untouched), 0);
            }
        }
        assert!(colors[0][0] > 160 && colors[0][1] < 10, "{colors:?}");
        assert!(colors[1].iter().all(|&v| v > 100) && colors[1][0].abs_diff(colors[1][1]) < 30, "{colors:?}");
        assert!(colors[2][0] < 10 && colors[2][1] > 150, "{colors:?}");
        metal.edit(|p: &mut Standard| p.roughness = 0.1)?;
        scene[post].transform.origin.z = 7.;
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let miss = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(changed(&plain, &miss), 0);
        assert!(pixel(&miss)[1] > 160);
        assert_eq!(gpu.pipelines_made(), loaded);
    }
    Ok(())
}

params! { struct Paving("rich") {
    mapping: u32 = 1, vary: u32 = 1, over: u32 = 3, pictures: u32 = 0, wets: bool = false,
    unshaded: bool = false, alone: bool = true, normal_strength: f32 = 1.,
    tint: Color = Color::rgb(0.75, 0.77, 0.8), surface: Vec4 = Vec4::new(1., 0.1, 0., 0.),
    tile: f32 = 1., wet: f32 = 0., flow: Vec2 = Vec2::ZERO,
    over_color: Vec4 = Vec4::new(0.8, 0.7, 0.6, 0.14), over_numbers: Vec4 = Vec4::new(1., 0.4, 0.2, 0.7),
    rise: Vec4 = Vec4::ZERO, sway: Vec4 = Vec4::ZERO, painted: bool = false, bend: f32 = 0., alpha_cut: f32 = 0.,
    albedo_texture: Texture = white, normal_texture: Texture = white, orm_texture: Texture = white,
    emission_texture: Texture = white, height_texture: Texture = white, over_texture: Texture = white,
    over_normal_texture: Texture = white, mask_texture: Texture = white,
    waterline: Vec2 = Vec2::ZERO, water_area: Vec4 = Vec4::ZERO,
} }

/// A floor at an odd angle, so that its depth uses every bit, and a slab of the same stone beside it.
fn paved(stone: &Material, slab: &Material) -> Result<(Scene, View, NodeId)> {
    let (mut scene, tile, _) = floor()?;
    scene[tile].material_override = Some(stone.clone());
    scene[tile].transform.basis = Basis::from_axis_angle(Vec3::new(0.3, 0.2, 1.).normalized(), 0.021);
    scene.add(Node::from(cuboid(Vec3::new(0.7, 0.9, 0.7))?).material(slab.clone()).at(at(-1.7, 0.45, 0.4)));
    let mut view = camera(false);
    view.camera = at(0.37, 1.13, 4.1).looking_at(Vec3::new(0.05, 0.31, 0.), Vec3::UP).into();
    Ok((scene, view, tile))
}

#[test]
fn a_later_cell_can_polish_stone_that_was_loaded_without_polish() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    // The same constants, and only the later floor is polished.
    let slab = Material::new(Paving::default());
    let mut stone = Material::new(Paving::default());
    stone.polish = true;
    let (mut scene, mut view, floor) = paved(&stone, &slab)?;
    view.layers = 1;
    scene.set_cell(floor, Some(DrawCell { name: "floor".into(), door: false }));
    for samples in [1, 4] {
        let mut pictures = vec![];
        for exact in [true, false] {
            scene[floor].layers = if exact { 1 } else { 2 };
            let mut r = Renderer::new(&gpu, "", quality(samples))?;
            r.load_cells(&gpu, StreamBudget::default())?;
            r.anticipate(&gpu, "rich")?;
            assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
            r.load(&gpu, &scene, &view)?;
            r.load_cell_targets(&gpu, &view, false)?;
            r.finish_loading();
            let made = gpu.pipelines_made();
            scene[floor].layers = 1;
            assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
            let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
            let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
            assert_eq!(r.recorded_samples()?, samples);
            assert_eq!(r.polish().unwrap().draws, 1);
            assert!(changed(&image, &plain) > 400);
            assert_eq!(gpu.pipelines_made(), made);
            pictures.push(image);
        }
        assert_eq!(changed(&pictures[0], &pictures[1]), 0, "{samples}x");
    }
    Ok(())
}

#[test]
fn a_polished_floor_can_become_wet_in_play_beside_wet_stone_without_polish() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let soaked = Paving { wets: true, wet: 0.9, surface: Vec4::new(0., 0.5, 0., 0.), ..Default::default() };
    let slab = Material::new(soaked.clone());
    let mut stone = Material::new(Paving { wets: false, wet: 0., ..soaked.clone() });
    stone.polish = true;
    for samples in [1, 4] {
        let mut pictures = vec![];
        for exact in [true, false] {
            stone.set(if exact { soaked.clone() } else { Paving { wets: false, wet: 0., ..soaked.clone() } })?;
            let (scene, view, _) = paved(&stone, &slab)?;
            let mut r = Renderer::new(&gpu, "", quality(samples))?;
            r.load(&gpu, &scene, &view)?;
            r.finish_loading();
            let made = gpu.pipelines_made();
            draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
            stone.set(soaked.clone())?;
            pictures.push(draw(&gpu, &mut graph, &mut r, &scene, &view, false)?);
            assert_eq!(r.polish().unwrap().draws, 1);
            assert_eq!(gpu.pipelines_made(), made);
        }
        assert_eq!(changed(&pictures[0], &pictures[1]), 0, "{samples}x");
    }
    Ok(())
}

/// The same with rays: the general pipelines of both extra drawings, and nothing compiles.
#[test]
fn a_floor_that_becomes_wet_in_play_also_gets_its_rays() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::with_rays()?;
    if gpu.can_trace().is_err() {
        return Ok(());
    }
    let mut graph = Graph::new(&gpu, 0)?;
    let wet = Paving { wets: true, wet: 0.9, surface: Vec4::new(0., 0.5, 0., 0.), ..Default::default() };
    let dry = Paving { wets: false, wet: 0., ..wet.clone() };
    let slab = Material::new(wet.clone());
    let mut stone = Material::new(dry.clone());
    stone.polish = true;
    let mut pictures = vec![];
    for loaded in [&wet, &dry] {
        stone.set(loaded.clone())?;
        let (mut scene, mut view, _) = paved(&stone, &slab)?;
        // Above the top of the picture.
        let red = Material::new(Unshaded { albedo: Color::rgb(1., 0., 0.) });
        scene.add(Node::from(cuboid(Vec3::new(10., 1., 1.))?).material(red).at(at(0., 4.5, -2.)));
        view.environment.rays = Some(Rays { mirrors: true, ..Default::default() });
        let mut r = Renderer::new(&gpu, "", quality(4))?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        let made = gpu.pipelines_made();
        draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        stone.set(wet.clone())?;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        let report = r.ray_mirror_report().unwrap();
        assert!(report.fault.is_none() && report.draws == 1, "{report:?}");
        assert_eq!(gpu.pipelines_made(), made);
        r.skip = Some("ray mirror".into());
        r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert!(changed(&image, &r.read_back(&gpu)?) > 400);
        pictures.push(image);
    }
    assert_eq!(changed(&pictures[0], &pictures[1]), 0);
    Ok(())
}

#[test]
fn a_reflection_is_as_bright_at_the_foot_of_a_post_as_higher_up() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, tile, post) = floor()?;
    scene[post].material_override = Some(Material::new(Unshaded { albedo: Color::rgb(0.6, 0., 0.) }));
    let look = scene[tile].material_override.as_ref().unwrap();
    look.edit(|p: &mut Standard| p.roughness = 0.12)?;
    for samples in [1, 4] {
        let mut open = camera(false);
        open.camera = at(0., 1.6, 3.4).looking_at(Vec3::new(0., 0.2, 0.), Vec3::UP).into();
        let mut corner = open.clone();
        corner.environment.occlusion = Some(Occlusion { radius: 0.8, ..Default::default() });
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        r.load(&gpu, &scene, &open)?;
        r.load(&gpu, &scene, &corner)?;
        r.finish_loading();
        let mut column = |view: &View, skip| -> Result<Vec<u8>> {
            let image = draw(&gpu, &mut graph, &mut r, &scene, view, skip)?;
            assert_eq!(r.recorded_samples()?, samples);
            Ok((0..H).map(|y| image[4 * (y * W + W / 2)]).collect())
        };
        let foot = column(&open, true)?.iter().rposition(|r| *r > 100).expect("the post");
        // The first row below it still has a part of the post itself.
        let below = foot + 2..foot + 32;
        let [free, near] = [column(&open, false)?, column(&corner, false)?].map(|c| c[below.clone()].to_vec());
        let [low, high] = [near.iter().min(), near.iter().max()].map(|v| *v.unwrap());
        assert!(low > 100 && high - low <= 6, "{samples}x from the foot down: {near:?}, without occlusion {free:?}");
        assert!(free.iter().zip(&near).all(|(a, b)| a.abs_diff(*b) <= 1), "{samples}x: {free:?} {near:?}");
    }
    Ok(())
}

params! { struct Soft("early_stone") {
    albedo: Color = Color::WHITE, emission: Color = Color::BLACK, emission_energy: f32 = 1., metallic: f32 = 0.,
    metallic_specular: f32 = 0.5, roughness: f32 = 0.6, normal_scale: f32 = 1., vertex_color: bool = false,
    normal_enabled: bool = false, albedo_texture: Texture = white, normal_texture: Texture = white,
} }

#[test]
fn a_lit_shader_with_early_parts_loads_beside_a_polished_floor() -> Result<()> {
    // Both bring their own pictures in the last group. Only one of them is ever bound.
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let folder = std::env::temp_dir().join(format!("agentengine-early-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let light = "#include \"include/lighting.wgsl\"";
    let text = agentengine_gpu::library("standard.wgsl")
        .expect("a shader of the engine")
        .replacen("shadow=shared", "shadow=shared early=half", 1)
        .replacen(light, &format!("{light}\n#include \"include/early.wgsl\""), 1)
        .replacen(
            "    return lit();",
            "    if EARLY { ALBEDO *= early_parts(in.clip, in.draw).first.rgb; }\n    return lit();",
            1,
        )
        + "
@fragment fn fs_half(in: Varyings, @builtin(front_facing) front: bool) -> Early {
    load_fragment(in.draw, in.clip, in.view_position, front);
    return Early(vec4f(0.0, 1.0, 0.0, early_owner(in.draw)), vec4f(0.0));
}
";
    std::fs::write(folder.join("early_stone.wgsl"), text)?;
    let (mut scene, ..) = floor()?;
    let mut stone = Material::new(Soft::default());
    stone.polish = true;
    scene.add(Node::from(cuboid(Vec3::splat(0.6))?).material(stone).at(at(-1.2, 0.3, 0.8)));
    let mut view = camera(false);
    view.environment.ambient_energy = 0.8;
    let mut r = Renderer::new(&gpu, &folder, quality(4))?;
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
    assert_eq!(r.polish().unwrap().draws, 1, "only the floor traces");
    let green = image.chunks_exact(4).filter(|p| p[1] > 60 && p[0] < 20 && p[2] < 20).count();
    assert!(green > 200, "{green} pixels show the early color");
    std::fs::remove_dir_all(folder)?;
    Ok(())
}

#[test]
fn a_cloud_shades_the_sun_on_a_polished_floor_but_not_its_reflection() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        // Only the sun makes this floor blue. All of its red is a reflection, of the post or of the sky.
        let (mut scene, floor, _) = floor()?;
        let mut blue = Material::new(Standard {
            albedo: Color::rgb(0., 0., 1.),
            metallic_specular: 1.,
            roughness: 0.06,
            ..Default::default()
        });
        blue.polish = true;
        scene[floor].material_override = Some(blue);
        let mut view = camera(false);
        let env = &mut view.environment;
        env.ambient_energy = 0.;
        env.sky = Some(Material::new(GradientSky::default()));
        env.reflection = true;
        let sun = Transform3D::IDENTITY.looking_at(Vec3::new(-0.3, -1., 0.2), Vec3::UP);
        env.sun = Some(Directional { pose: sun.into(), energy: 0.6, specular: 0., ..Default::default() });
        let clouds = Cover { amount: 1., size: 600., height: 300., shade: 0.9, draw: true, ..Default::default() };
        let mut cloudy = view.clone();
        cloudy.environment.cover = Some(clouds);
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        r.load(&gpu, &scene, &view)?;
        r.load(&gpu, &scene, &cloudy)?;
        r.finish_loading();
        let ready = gpu.pipelines_made();
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &cloudy, true)?;
        let [clear, shaded] = [&view, &cloudy].map(|v| draw(&gpu, &mut graph, &mut r, &scene, v, false));
        let (clear, shaded) = (clear?, shaded?);
        assert!(r.polish().is_some() && r.cover().is_some());
        assert_eq!(gpu.pipelines_made(), ready);
        // The post ends in row 116, and below it lies nothing but the floor.
        for i in W * 120..W * H {
            let [clear, shaded] = [&clear, &shaded].map(|p| [p[4 * i], p[4 * i + 2]]);
            assert!(clear[0].abs_diff(shaded[0]) <= 1, "{samples}x: the mirror goes from {clear:?} to {shaded:?}");
            assert!(shaded[1] + 60 < clear[1], "{samples}x: the floor goes from {clear:?} to {shaded:?}");
        }
        let post = |p: &[u8]| p[4 * (W * 130 + W / 2)];
        assert!(post(&shaded) > post(&plain) + 10, "{samples}x: {} and {}", post(&shaded), post(&plain));
    }
    Ok(())
}

/// The rays from the lower half of the ball go down to the plate, each with another slope. Nothing hides the plate
/// there, so no pixel may be darker than those around it.
#[test]
fn a_ball_reflects_what_it_stands_on_without_dots() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let mut metal = Material::new(Standard { metallic: 1., roughness: 0.105, ..Default::default() });
    metal.polish = true;
    scene.add(Node::from(sphere(0.55, 48)?).material(metal));
    let red = Material::new(Unshaded { albedo: Color::rgb(1., 0., 0.) });
    scene.add(Node::from(cuboid(Vec3::new(8., 0.045, 8.))?).material(red).at(at(0., -0.565, 0.)));
    const SIZE: [usize; 2] = [640, 360];
    for (samples, fine) in [(1, false), (4, false), (1, true), (4, true)] {
        let mut view = camera(fine);
        view.camera = at(0., 0.3, 4.).into();
        view.projection = Projection::Perspective { fov_y: 30. };
        let quality = Quality { size: SIZE.map(|v| v as u32), ..quality(samples) };
        let mut r = Renderer::new(&gpu, "", quality)?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        let plain = draw(&gpu, &mut graph, &mut r, &scene, &view, true)?;
        let image = draw(&gpu, &mut graph, &mut r, &scene, &view, false)?;
        assert_eq!(r.recorded_samples()?, samples);
        // Without its reflection the ball is black. Look only where the pixels around are on the ball too.
        let red = |a: &[u8], x: usize, y: usize| i32::from(a[4 * (SIZE[0] * y + x)]);
        let ball = |x, y| red(&plain, x, y) < 10;
        let (mut found, mut dots) = (0, 0);
        for y in 180..SIZE[1] - 3 {
            for x in 3..SIZE[0] - 3 {
                if !(ball(x - 3, y) && ball(x + 3, y) && ball(x, y - 3) && ball(x, y + 3)) {
                    continue;
                }
                let here = red(&image, x, y);
                found += usize::from(here > 100);
                let row = red(&image, x - 3, y).min(red(&image, x + 3, y));
                let column = red(&image, x, y - 3).min(red(&image, x, y + 3));
                dots += usize::from(here + 20 < row.max(column));
            }
        }
        assert!(found > 2000, "{samples}x, fine={fine}: the ball shows the plate in only {found} pixels");
        // A few faint ones are left.
        assert!(dots <= 60, "{samples}x, fine={fine}: {dots} dark dots among {found} pixels");
    }
    Ok(())
}
