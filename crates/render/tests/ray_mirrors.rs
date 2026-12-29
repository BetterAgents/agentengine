//! The fallback and shader validation run on any card. Only actual ray results require hardware.
#[path = "ray_mirrors/fixture.rs"]
mod fixture;

use agentengine_core::{Color, Result, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Standard, Unshaded, cuboid},
    *,
};
use fixture::{at, paint, plate, post, scene, view};

const W: usize = 240;
const H: usize = 160;

fn quality(samples: u32) -> Quality {
    Quality { size: [W as u32, H as u32], samples, shadow_size: 64, ..Default::default() }
}

fn native() -> Result<Option<Gpu>> {
    let gpu = Gpu::with_rays()?;
    if let Err(reason) = gpu.can_trace() {
        eprintln!("No native mirror queries on {}. {reason}", gpu.adapter.get_info().name);
        assert!(!reason.fix.is_empty());
        return Ok(None);
    }
    Ok(Some(gpu))
}

fn picture(r: &mut Renderer, gpu: &Gpu, graph: &mut Graph, scene: &Scene, view: &View) -> Result<Vec<u8>> {
    r.draw(gpu, graph, scene, view)?.0.wait(gpu)?;
    r.read_back(gpu)
}

fn rgb(image: &[u8], x: usize, y: usize) -> [u8; 3] {
    let i = 4 * (y * W + x);
    image[i..i + 3].try_into().unwrap()
}

fn centre(image: &[u8]) -> [u8; 3] {
    rgb(image, W / 2, H / 2)
}

fn same(a: &[u8], b: &[u8]) {
    assert_eq!(a.len(), W * H * 4);
    assert_eq!(a.len(), b.len());
    let different = a.chunks_exact(4).zip(b.chunks_exact(4)).position(|(a, b)| a != b);
    if let Some(i) = different {
        let (x, y) = (i % W, i / W);
        panic!("first changed pixel at {x},{y} {:?} vs {:?}", &a[4 * i..4 * i + 4], &b[4 * i..4 * i + 4]);
    }
}

#[test]
fn both_material_routes_and_the_compute_shader_validate_without_a_ray_device() -> Result<()> {
    agentengine_gpu::compose("ray_mirror.wgsl")?;
    agentengine_gpu::compose("standard.wgsl")?;
    agentengine_gpu::compose("soft.wgsl")?;
    Ok(())
}

#[test]
fn a_regular_device_preserves_the_screen_or_the_first_drawing_byte_for_byte() -> Result<()> {
    let gpu = Gpu::headless()?;
    let reason = gpu.can_trace().unwrap_err();
    let mut graph = Graph::new(&gpu, 0)?;
    let (scene, _, screen) = post()?;
    let mut plain = screen.clone();
    plain.environment.mirrors = None;
    for samples in [1, 4] {
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        for wanted in [&plain, &screen] {
            let mut ordinary = wanted.clone();
            ordinary.environment.rays = None;
            r.load(&gpu, &scene, &ordinary)?;
            let loaded = r.pipeline_count();
            r.load(&gpu, &scene, wanted)?;
            assert_eq!(loaded, r.pipeline_count());
        }
        r.finish_loading();
        let made = gpu.pipelines_made();
        let mut pictures = Vec::new();
        for wanted in [&plain, &screen] {
            let mut ordinary = wanted.clone();
            ordinary.environment.rays = None;
            let before = picture(&mut r, &gpu, &mut graph, &scene, &ordinary)?;
            let allocations = r.view_allocations();
            assert!(r.ray_report().is_none() && r.ray_mirror_report().is_none());
            r.set_ray_mirror_overlay(true);
            let missing = picture(&mut r, &gpu, &mut graph, &scene, wanted)?;
            assert_eq!(r.recorded_samples()?, samples);
            assert_eq!(r.view_allocations(), allocations);
            assert_eq!(r.ray_report().unwrap().fault.as_ref(), Some(&reason));
            assert!(r.ray_group().is_none() && r.ray_mirror_report().is_none());
            assert_eq!(r.polish().is_some(), wanted.environment.mirrors.is_some());
            same(&before, &missing);
            r.set_ray_mirror_overlay(false);
            same(&before, &picture(&mut r, &gpu, &mut graph, &scene, &ordinary)?);
            pictures.push(before);
        }
        // The fallback really has an on-screen reflection to preserve.
        assert!(rgb(&pictures[0], W / 2, 125)[0] < 32 && rgb(&pictures[1], W / 2, 125)[0] > 160);
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn the_first_box_behind_the_eye_moves_and_a_miss_never_reuses_its_colour() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let (mut scene, floor, lamp) = scene()?;
        let green =
            scene.add(Node::from(cuboid(Vec3::new(1., 0.15, 0.8))?).material(paint(0., 1., 0.)).at(at(2., 4., 0.)));
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        for screen in [false, true] {
            r.load(&gpu, &scene, &view(screen, false))?;
        }
        r.finish_loading();
        let made = gpu.pipelines_made();
        for (screen, parallel) in [(false, false), (true, false), (true, true), (false, true)] {
            let view = view(screen, parallel);
            let mut draw = |r: &mut Renderer, scene: &Scene| picture(r, &gpu, &mut graph, scene, &view);
            r.skip = Some("rays".into());
            let without = draw(&mut r, &scene)?;
            assert!(r.ray_group().is_none() && r.ray_mirror_report().is_none());
            r.skip = Some("ray mirror".into());
            same(&without, &draw(&mut r, &scene)?);
            assert!(r.ray_group().is_some() && r.ray_mirror_report().is_none());
            r.skip = None;
            let red = draw(&mut r, &scene)?;
            let report = r.ray_mirror_report().expect("a marked floor");
            assert!(report.fault.is_none(), "{report:?}");
            assert_eq!((report.draws, report.triangles, report.screen, report.samples), (1, 12, screen, samples));
            assert_eq!(report.bytes, (W * H * 8) as u64 * u64::from(1 + samples));
            assert_eq!(r.polish().unwrap().levels > 0, screen);
            assert!(matches!(centre(&red), [170.., 0..=12, 0..=12]));
            assert!(centre(&without)[0] < 15);
            scene[green].transform.origin.x = 0.;
            let blocked = draw(&mut r, &scene)?;
            assert!(matches!(centre(&blocked), [0..=12, 170.., 0..=12]));
            scene[green].transform.origin.x = 2.;
            same(&red, &draw(&mut r, &scene)?);
            scene[lamp].transform.origin.x = -1.4;
            let moved = draw(&mut r, &scene)?;
            assert_eq!(centre(&moved), centre(&without));
            let left = if parallel { 64 } else { 95 };
            assert!(rgb(&moved, left, H / 2)[0] > 160);
            scene[lamp].transform.origin.x = 0.;
            same(&red, &draw(&mut r, &scene)?);
            let metal = scene[floor].material_override.clone().unwrap();
            let mut line = Vec::new();
            for roughness in [0.12, 0.32, 0.4, 0.7] {
                metal.edit::<Standard>(|p| p.roughness = roughness)?;
                let image = draw(&mut r, &scene)?;
                line.push(centre(&image)[0]);
                if roughness >= 0.4 {
                    r.skip = Some("rays".into());
                    same(&image, &draw(&mut r, &scene)?);
                    r.skip = None;
                }
            }
            assert!(line[0] > line[1] && line[1] > line[2] && line[2] == line[3], "{line:?}");
            metal.edit::<Standard>(|p| p.roughness = 0.06)?;
        }
        scene.remove(lamp);
        scene.remove(green);
        let view = view(true, false);
        let miss = picture(&mut r, &gpu, &mut graph, &scene, &view)?;
        r.skip = Some("rays".into());
        same(&miss, &picture(&mut r, &gpu, &mut graph, &scene, &view)?);
        r.skip = None;
        r.set_ray_mirror_overlay(true);
        assert_eq!(centre(&picture(&mut r, &gpu, &mut graph, &scene, &view)?), [0, 0, 255]);
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_full_screen_hit_spends_no_ray_and_a_partial_hit_shares_one_reflection() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let (mut scene, panel, hybrid) = post()?;
        let mut screen = hybrid.clone();
        screen.environment.rays = None;
        let mut ray = hybrid.clone();
        ray.environment.mirrors = None;
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        for v in [&screen, &hybrid, &ray] {
            r.load(&gpu, &scene, v)?;
        }
        r.finish_loading();
        let made = gpu.pipelines_made();
        let mut draw = |r: &mut Renderer, scene: &Scene, v: &View| picture(r, &gpu, &mut graph, scene, v);
        let seen = draw(&mut r, &scene, &screen)?;
        let filled = draw(&mut r, &scene, &hybrid)?;
        r.set_ray_mirror_overlay(true);
        let queries = draw(&mut r, &scene, &hybrid)?;
        assert!(r.ray_mirror_report().unwrap().inspection);
        // Well inside the foot of the post. Compare all four bytes at every fully covered pixel.
        for y in 120..135 {
            for x in 114..126 {
                let i = 4 * (W * y + x);
                assert!(seen[i] > 160, "no screen hit at {x},{y}");
                assert_eq!(rgb(&queries, x, y), [0; 3], "spent a ray at {x},{y}");
                assert_eq!(seen[i..i + 4], filled[i..i + 4], "{samples} samples at {x},{y}");
            }
        }
        // Move it into the screen confidence fade. Both answers see solid red. Adding them
        // twice would be too bright, throwing away either share would be too dark.
        scene[panel].transform.origin.x = 2.95;
        scene[panel].material_override.as_ref().unwrap().edit::<Unshaded>(|p| p.albedo = Color::rgb(0.72, 0., 0.))?;
        let queries = draw(&mut r, &scene, &hybrid)?;
        r.set_ray_mirror_overlay(false);
        let seen = draw(&mut r, &scene, &screen)?;
        let filled = draw(&mut r, &scene, &hybrid)?;
        let whole = draw(&mut r, &scene, &ray)?;
        let mut checked = 0;
        for y in 120..135 {
            for x in 220..234 {
                let partial = rgb(&queries, x, y);
                let screen = rgb(&seen, x, y)[0];
                let full = rgb(&whole, x, y)[0];
                if partial[0] > 240 && partial[1] > 240 && (38..150).contains(&screen) && full > 160 {
                    let combined = rgb(&filled, x, y)[0];
                    assert!(
                        combined.abs_diff(full) <= 3,
                        "{samples}x, {x},{y} screen {screen}, ray {full}, combined {combined}"
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked >= 25, "only {checked} partial hits at {samples}x");
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_one_pixel_strip_straddling_two_pixels_preserves_uncovered_samples() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, floor, _) = scene()?;
    scene.remove(floor);
    // A blue surface below the mirror supplies the other two samples. The lamp is red.
    scene.add(Node::from(cuboid(Vec3::new(10., 0.2, 10.))?).material(paint(0., 0., 1.)).at(at(0., -1., 0.)));
    let pixel = 4. / H as f32;
    let strip = scene.add(Node::from(cuboid(Vec3::new(pixel, 0.1, 2.))?).material(plate()).at(at(0., -0.05, 0.)));
    let view = view(true, true);
    let mut r = Renderer::new(&gpu, "", quality(4))?;
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    let mut draw = |r: &mut Renderer, scene: &Scene| picture(r, &gpu, &mut graph, scene, &view);
    r.skip = Some("rays".into());
    let before = draw(&mut r, &scene)?;
    r.skip = None;
    let reflected = draw(&mut r, &scene)?;
    assert_eq!(r.recorded_samples()?, 4);
    r.set_ray_mirror_overlay(true);
    let queries = draw(&mut r, &scene)?;
    r.set_ray_mirror_overlay(false);
    scene[strip].transform.origin.x = pixel * 0.5;
    let solid = draw(&mut r, &scene)?;
    for y in H / 2 - 12..H / 2 + 12 {
        for x in W / 2 - 1..=W / 2 {
            let [red, green, blue] = rgb(&reflected, x, y);
            let query = rgb(&queries, x, y);
            assert!((124..=131).contains(&query[0]) && query[1..] == [0, 0], "{x},{y} {query:?}");
            assert!(blue > 95 && blue < 160 && green < 5);
            assert_eq!(blue, rgb(&before, x, y)[2], "changed uncovered samples at {x},{y}");
            let full = rgb(&solid, W / 2, y)[0];
            assert!(full > 170 && (2 * i32::from(red) - i32::from(full)).abs() <= 3, "half {red} vs full {full}");
        }
        for x in [W / 2 - 2, W / 2 + 1] {
            assert_eq!(rgb(&queries, x, y), [0; 3]);
            assert_eq!(rgb(&reflected, x, y), rgb(&before, x, y));
        }
    }
    Ok(())
}

#[test]
fn independent_views_keep_their_own_reflection_and_abandoned_builds_are_never_queried() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, _, lamp) = scene()?;
    let first = view(true, false);
    let mut other = view(true, true);
    other.camera.origin[0] = 1.;
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    r.load(&gpu, &scene, &first)?;
    r.load(&gpu, &scene, &other)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    let a = picture(&mut r, &gpu, &mut graph, &scene, &first)?;
    let b = picture(&mut r, &gpu, &mut graph, &scene, &other)?;
    assert_ne!(centre(&a), centre(&b));
    r.record(&gpu, &mut graph, &scene, &first)?;
    let saved = r.output()?;
    r.record(&gpu, &mut graph, &scene, &other)?;
    graph.submit(&gpu)?.wait(&gpu)?;
    let mut earlier = gpu.arrived(gpu.bring(saved.texture())?)?;
    earlier.iter_mut().skip(3).step_by(4).for_each(|alpha| *alpha = 255);
    same(&a, &earlier);
    same(&b, &r.read_back(&gpu)?);

    // Give the abandoned view an entirely new mesh, not just a new transform or colour.
    scene.remove(lamp);
    scene.add(Node::from(cuboid(Vec3::new(1.1, 0.5, 1.7))?).material(paint(0., 1., 0.)).at(at(0., 4., 0.)));
    r.record(&gpu, &mut graph, &scene, &first)?;
    graph.begin(&gpu);
    let rebuilt = picture(&mut r, &gpu, &mut graph, &scene, &first)?;
    assert!(matches!(centre(&rebuilt), [0..=12, 170.., 0..=12]));
    same(&rebuilt, &picture(&mut r, &gpu, &mut graph, &scene, &first)?);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn a_changed_cutout_can_fail_the_scene_for_one_picture_and_recover() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    for samples in [1, 4] {
        let (mut scene, _, _) = scene()?;
        let hole = Texture::rgba8(1, 1, vec![255, 255, 255, 0])?;
        let cut = Material::new(models::CutLook { albedo_texture: hole.clone(), alpha_cut: 0.5, ..Default::default() });
        scene.add(Node::from(cuboid(Vec3::new(1., 0.1, 1.))?).material(cut.clone()).at(at(0., 4., 0.)));
        let view = view(true, false);
        let mut screen = view.clone();
        screen.environment.rays = None;
        let mut r = Renderer::new(&gpu, "", quality(samples))?;
        r.load(&gpu, &scene, &screen)?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        let made = gpu.pipelines_made();
        let mut draw = |r: &mut Renderer, v: &View| picture(r, &gpu, &mut graph, &scene, v);
        let through = draw(&mut r, &view)?;
        assert!(centre(&through)[0] > 170);
        let opaque = Texture::rgba8(1, 1, vec![255; 4])?;
        cut.edit::<models::CutLook>(|p| p.albedo_texture = opaque)?;
        assert!(centre(&draw(&mut r, &view)?)[0] < 150);
        let target = Texture::target(2, 2)?;
        cut.edit::<models::CutLook>(|p| p.albedo_texture = target)?;
        r.set_ray_mirror_overlay(true);
        let fallback = draw(&mut r, &view)?;
        assert!(r.ray_group().is_none() && r.ray_mirror_report().is_none());
        let reason = r.ray_report().unwrap().fault.as_ref().unwrap();
        assert!(reason.cause.contains("render target") && !reason.fix.is_empty(), "{reason}");
        r.set_ray_mirror_overlay(false);
        same(&fallback, &draw(&mut r, &screen)?);
        cut.edit::<models::CutLook>(|p| p.albedo_texture = hole)?;
        same(&through, &draw(&mut r, &view)?);
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_screen_hit_on_half_the_samples_still_leaves_the_background_alone() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    // At three metres this is one pixel wide, centred between two columns. Only two
    // samples per column are polished. The background is pure blue, the post pure red.
    scene.add(Node::from(cuboid(Vec3::new(0.022, 0.1, 6.))?).material(plate()).at(at(0., -0.05, 0.)));
    scene.add(Node::from(cuboid(Vec3::new(0.84, 1.6, 0.4))?).material(paint(1., 0., 0.)).at(at(0., 0.8, 0.)));
    let mut hybrid = view(true, false);
    hybrid.camera = at(0., 1., 4.).into();
    hybrid.environment.background = Color::rgb(0., 0., 1.);
    let mut screen = hybrid.clone();
    screen.environment.rays = None;
    let mut r = Renderer::new(&gpu, "", quality(4))?;
    r.load(&gpu, &scene, &screen)?;
    r.load(&gpu, &scene, &hybrid)?;
    r.finish_loading();
    r.skip = Some("polish".into());
    let first = picture(&mut r, &gpu, &mut graph, &scene, &screen)?;
    r.skip = None;
    let seen = picture(&mut r, &gpu, &mut graph, &scene, &screen)?;
    let both = picture(&mut r, &gpu, &mut graph, &scene, &hybrid)?;
    r.set_ray_mirror_overlay(true);
    let queries = picture(&mut r, &gpu, &mut graph, &scene, &hybrid)?;
    assert_eq!(r.recorded_samples()?, 4);
    let mut hits = 0;
    for y in 121..131 {
        for x in W / 2 - 1..=W / 2 {
            let [red, _, blue] = rgb(&seen, x, y);
            if red > 85 && (120..136).contains(&blue) {
                assert_eq!(blue, rgb(&first, x, y)[2]);
                assert_eq!(rgb(&queries, x, y), [0; 3]);
                let i = 4 * (y * W + x);
                assert_eq!(seen[i..i + 4], both[i..i + 4]);
                hits += 1;
            }
        }
    }
    assert!(hits >= 8, "only {hits} half-covered screen hits");
    Ok(())
}

#[test]
fn the_current_normal_map_and_origin_set_the_direction_and_far_limits_the_hit() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let (scene, floor, _) = scene()?;
    let metal = scene[floor].material_override.clone().unwrap();
    let tilted = Texture::rgba8(1, 1, vec![164, 128, 255, 255])?;
    metal.edit::<Standard>(|p| p.normal_texture = tilted)?;
    let mut view = view(false, true);
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    let mut draw = |v: &View| picture(&mut r, &gpu, &mut graph, &scene, v);
    let first = draw(&view)?;
    assert!(centre(&first)[0] > 170);
    view.shift = [1024., -256., 512.];
    assert_eq!(centre(&first), centre(&draw(&view)?));
    view.far = 4.;
    assert!(centre(&draw(&view)?)[0] < 15);
    view.far = 10.;
    assert!(centre(&draw(&view)?)[0] > 170);
    metal.edit::<Standard>(|p| p.normal_enabled = true)?;
    assert!(centre(&draw(&view)?)[0] < 15);
    metal.edit::<Standard>(|p| p.normal_enabled = false)?;
    assert_eq!(centre(&first), centre(&draw(&view)?));
    Ok(())
}

#[test]
fn the_hit_receives_emission_the_sun_one_shadow_and_a_lamp_outside_the_camera() -> Result<()> {
    let Some(gpu) = native()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let (mut scene, floor, lamp) = scene()?;
    // The underside of a white box sees the sun below it. Keep the floor out of the shadow mask.
    scene[floor].shadow = Shadow::Off;
    let white = Material::new(Standard { metallic_specular: 0., ..Default::default() });
    scene[lamp].material_override = Some(white.clone());
    let blocker = scene.add(Node::from(cuboid(Vec3::new(1., 0.1, 1.))?).material(paint(1., 0., 0.)).at(at(3., 4., 0.)));
    scene[blocker].shadow = Shadow::Only;
    let mut view = view(false, true);
    view.environment.ambient_energy = 0.;
    view.environment.sun = Some(Directional {
        pose: at(0., 0., 0.).looking_at(Vec3::UP, Vec3::new(0., 0., -1.)).into(),
        color: Color::rgb(0., 1., 0.),
        specular: 0.,
        ..Default::default()
    });
    let mut r = Renderer::new(&gpu, "", quality(1))?;
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    let mut draw = |scene: &Scene| picture(&mut r, &gpu, &mut graph, scene, &view);
    assert!(matches!(centre(&draw(&scene)?), [0..=12, 170.., 0..=12]));
    scene[blocker].transform.origin.x = 0.;
    assert!(centre(&draw(&scene)?).into_iter().all(|c| c <= 12));
    white.edit::<Standard>(|p| p.emission = Color::rgb(0.8, 0., 0.))?;
    assert!(matches!(centre(&draw(&scene)?), [150.., 0..=12, 0..=12]));
    let light = Light { color: Color::rgb(0., 0., 1.), specular: 0., range: 2., ..Default::default() };
    scene.add(Node::from(light).at(at(0., 4.3, 0.)));
    assert!(matches!(centre(&draw(&scene)?), [150.., 0..=12, 150..]));
    Ok(())
}
