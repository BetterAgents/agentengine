//! Reconstruction in the ordinary render graph, on a headless device.
use agentengine_core::{Basis, Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Glass, Grade, Unshaded, cuboid},
    *,
};
use std::sync::Arc;

const RENDER: [u32; 2] = [97, 55];
const DISPLAY: [u32; 2] = [173, 98];

fn renderer(gpu: &Gpu) -> Result<Renderer> {
    Renderer::new(gpu, "no folder", Quality { size: RENDER, samples: 1, shadow_size: 32, ..Default::default() })
}

fn view(size: [u32; 2], background: Color) -> Result<View> {
    let mut v = View::to(&Texture::target(size[0], size[1])?)?;
    v.environment.background = background;
    v.environment.temporal = Some(Temporal { method: Method::Fsr, output: size, cut: false, seconds: 1. / 60. });
    Ok(v)
}

fn objects() -> Result<Scene> {
    let mut scene = Scene::new();
    let lamp = Node::from(cuboid(Vec3::new(0.44, 0.61, 0.04))?)
        .material(Material::new(Unshaded { albedo: Color::new(2., 1.2, 0.1, 1.) }));
    let id = scene.add(lamp);
    scene[id].transform.origin = Vec3::new(-0.17, 0., -2.);
    let glass = Glass { albedo: Color::new(0.3, 0.6, 0.9, 0.35), unshaded: true, ..Default::default() };
    let pane = Node::from(cuboid(Vec3::new(0.3, 0.41, 0.01))?).material(Material::new(glass));
    let id = scene.add(pane);
    scene[id].transform.origin = Vec3::new(0.12, 0., -1.5);
    Ok(scene)
}

#[test]
fn two_views_only_reuse_presented_samples() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let scene = objects()?;
    let mut r = renderer(&gpu)?;
    let mut a = view(DISPLAY, Color::rgb(0.65, 0.05, 0.02))?;
    let b = view([194, 110], Color::rgb(0.02, 0.06, 0.66))?;
    r.load(&gpu, &scene, &a)?;
    r.load(&gpu, &scene, &b)?;
    r.finish_loading();
    let count = (r.pipeline_count(), gpu.pipelines_made());
    let mut first = Vec::new();
    for (i, (expected_a, expected_b)) in [(1, 1), (2, 2), (3, 1), (1, 1)].into_iter().enumerate() {
        r.record(&gpu, &mut graph, &scene, &a)?;
        let report = r.upscale().unwrap();
        assert_eq!(
            report,
            UpscaleReport {
                requested: Method::Fsr,
                used: Some(Method::Fsr),
                render: RENDER,
                display: DISPLAY,
                samples: expected_a,
            }
        );
        let left = r.output()?;
        let left_frame = r.recorded_motion().unwrap();
        r.record(&gpu, &mut graph, &scene, &b)?;
        let right = r.output()?;
        assert_eq!(r.upscale().unwrap().samples, expected_b);
        let right_frame = r.recorded_motion().unwrap();
        if i == 2 {
            // Neither frame ever reaches the queue.
            graph.begin(&gpu);
            continue;
        }
        graph.submit(&gpu)?;
        left_frame.presented();
        if i != 1 {
            right_frame.presented();
        }
        let left = gpu.arrived(gpu.bring(left.texture())?)?;
        let right = gpu.arrived(gpu.bring(right.texture())?)?;
        assert_eq!(left.len(), 173 * 98 * 4);
        assert_eq!(right.len(), 194 * 110 * 4);
        assert!(left[0] > left[2] && right[2] > right[0]);
        if i == 0 {
            first = left;
        } else if i == 3 {
            assert!(first == left);
        }
    }
    a.environment.temporal.as_mut().unwrap().cut = true;
    r.draw(&gpu, &mut graph, &scene, &a)?;
    assert_eq!(r.upscale().unwrap().samples, 1);
    assert!(r.read_back(&gpu)? == first);
    assert_eq!(count, (r.pipeline_count(), gpu.pipelines_made()));
    Ok(())
}

#[test]
fn the_lens_uses_display_pixels_after_reconstruction() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = renderer(&gpu)?;
    let scene = objects()?;
    let mut v = view(DISPLAY, Color::rgb(0.08, 0.1, 0.12))?;
    let mut moving = v.camera;
    moving.origin[0] += 0.15;
    let e = &mut v.environment;
    e.range = Range::Scene { tone: Tone::Neutral, exposure: 0. };
    e.lens = Some(Material::new(Grade::default()));
    e.motion = Some(Arc::new(Motion { camera: [v.camera, moving], movers: vec![], fraction: 0.8, part: 1. }));
    e.focus = Some(Focus { opening: 0.14, ..Default::default() });
    e.autofocus = true;
    e.auto_exposure = true;
    e.bloom = Some(Bloom { strength: 0.5, ..Default::default() });
    r.load(&gpu, &scene, &v)?;
    r.finish_loading();
    let count = gpu.pipelines_made();
    r.draw(&gpu, &mut graph, &scene, &v)?;
    let image = r.read_back(&gpu)?;
    assert_eq!(image.len(), 173 * 98 * 4);
    assert_eq!(r.recorded_samples()?, 1);
    for part in ["bloom", "focus", "motion blur", "autofocus", "auto exposure"] {
        assert!(r.costs().iter().any(|name| name == part), "{part}");
    }
    let e = &mut v.environment;
    e.motion = None;
    e.focus = None;
    e.autofocus = false;
    e.auto_exposure = false;
    e.bloom = None;
    r.draw(&gpu, &mut graph, &scene, &v)?;
    let plain = r.read_back(&gpu)?;
    assert!(image.iter().zip(plain).filter(|(x, y)| x.abs_diff(*y) > 3).count() > 100);
    assert_eq!(gpu.pipelines_made(), count);
    Ok(())
}

#[test]
fn a_method_that_is_not_there_leaves_an_enlarged_picture_and_one_warning() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = renderer(&gpu)?;
    let scene = objects()?;
    let mut v = view(DISPLAY, Color::rgb(0.08, 0.1, 0.12))?;
    // More than four times as large is too much where MetalFX runs, and elsewhere it is not there.
    r.resize(40, 23);
    v.environment.temporal.as_mut().unwrap().method = Method::MetalFx;
    r.load(&gpu, &scene, &v)?;
    r.finish_loading();
    let count = gpu.pipelines_made();
    let mut pictures = vec![];
    for i in 0..3 {
        r.record(&gpu, &mut graph, &scene, &v)?;
        let report = r.upscale().unwrap();
        assert_eq!((report.requested, report.used, report.samples), (Method::MetalFx, None, 1));
        let warning = r.take_upscale_warning();
        assert_eq!(warning.is_some(), i == 0);
        // One names the heights that would do, the other the settings.
        let fix = if cfg!(target_os = "macos") { "height between" } else { "sky.upscale to fsr" };
        assert!(warning.is_none_or(|w| w.cause.starts_with("warning: MetalFX") && w.fix.contains(fix)));
        let frame = r.recorded_motion().unwrap();
        Renderer::submit(&gpu, &mut graph)?.wait(&gpu)?;
        frame.presented();
        assert_eq!(r.motion_report().unwrap().jitter, [0.; 2]);
        pictures.push(r.read_back(&gpu)?);
    }
    assert!(r.costs().iter().all(|name| !name.starts_with("FSR")));
    assert_eq!(gpu.pipelines_made(), count);
    // It stands still, and shows what the scene has.
    assert_eq!(pictures[0].len(), 173 * 98 * 4);
    assert!(pictures[0] == pictures[1] && pictures[1] == pictures[2]);
    let pixel = |x: usize, y: usize| &pictures[0][4 * (y * 173 + x)..][..3];
    assert!(pixel(75, 49)[0] > 200 && pixel(5, 5)[0] < 100, "{:?} {:?}", pixel(75, 49), pixel(5, 5));
    Ok(())
}

#[test]
fn a_small_loaded_view_lets_a_window_grow_and_shrink_without_compiling() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let scene = objects()?;
    let full = Quality { size: RENDER, samples: 4, shadow_size: 32, ..Default::default() };
    let mut r = Renderer::new(&gpu, "no folder", full)?;
    let mut window = view(DISPLAY, Color::BLACK)?;
    window.target = Target::Window;
    let request = window.environment.temporal.take().unwrap();
    r.load(&gpu, &scene, &window)?;
    let mut small = view([128, 72], Color::BLACK)?;
    small.environment.temporal = Some(Temporal { output: [128, 72], ..request });
    r.set_smoothing(1, Smoothing::Samples);
    r.resize(64, 36);
    r.load(&gpu, &scene, &small)?;
    r.finish_loading();
    let made = gpu.pipelines_made();
    for grown in [false, true, false, true] {
        window.environment.temporal = grown.then_some(request);
        r.set_smoothing(if grown { 1 } else { 4 }, Smoothing::Samples);
        r.resize(RENDER[0], RENDER[1]);
        r.draw(&gpu, &mut graph, &scene, &window)?;
        let size = if grown { DISPLAY } else { RENDER };
        assert_eq!(r.read_back(&gpu)?.len() as u32, 4 * size[0] * size[1]);
        assert_eq!(r.upscale().is_some(), grown);
        assert_eq!(gpu.pipelines_made(), made);
    }
    Ok(())
}

#[test]
fn a_cell_can_bring_other_light_to_a_temporal_view_without_compiling() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let scene = objects()?;
    let mut r = renderer(&gpu)?;
    let v = view(DISPLAY, Color::BLACK)?;
    let mut lights = vec![v.environment.clone(); 4];
    lights[1].air = Some(Air::default());
    lights[2].bloom = Some(Bloom { strength: 0.5, ..Default::default() });
    lights[3].focus = Some(Focus { opening: 0.14, ..Default::default() });
    lights[3].auto_exposure = true;
    r.anticipate(&gpu, "empty_sky")?;
    r.load(&gpu, &scene, &v)?;
    r.load_cell_lights(&gpu, &v, &lights, false)?;
    r.finish_loading();
    assert!(r.has_cell_lights(&lights));
    let made = gpu.pipelines_made();
    for (i, light) in lights.into_iter().enumerate() {
        r.draw(&gpu, &mut graph, &scene, &View { environment: light, ..v.clone() })?;
        assert_eq!(r.upscale().unwrap().used, Some(Method::Fsr));
        assert_eq!(gpu.pipelines_made(), made, "light {i}");
    }
    Ok(())
}

#[test]
fn reject_a_mismatched_target_or_a_late_request_before_recording() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut r = renderer(&gpu)?;
    let scene = Scene::new();
    let mut v = view(DISPLAY, Color::BLACK)?;
    v.environment.temporal.as_mut().unwrap().output = [194, 110];
    assert!(r.load(&gpu, &scene, &v).unwrap_err().fix.contains("display size"));
    v.environment.temporal.as_mut().unwrap().output = DISPLAY;
    r.finish_loading();
    let made = gpu.pipelines_made();
    assert!(r.load(&gpu, &scene, &v).unwrap_err().fix.contains("prepare_temporal"));
    assert_eq!(gpu.pipelines_made(), made);
    assert!(r.upscale().is_none());
    Ok(())
}

#[test]
fn motion_overlay_maps_display_pixel_centers_to_scene_texels() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = renderer(&gpu)?;
    let input = [99, 55];
    let display = [171, 95];
    r.resize(input[0], input[1]);
    let mut scene = Scene::new();
    // At ten pixels per unit the white box covers the lower right from (50, 28).
    let slab = Node::from(cuboid(Vec3::new(5., 3., 0.2))?).material(Material::new(Unshaded { albedo: Color::WHITE }));
    let id = scene.add(slab);
    scene[id].transform.origin = Vec3::new(2.55, -1.55, -3.);
    let mut full = view(display, Color::BLACK)?;
    full.projection = Projection::Orthographic { height: 5.5 };
    full.environment.vectors = Some(Arc::new(MotionVectors { overlay: true, ..Default::default() }));
    r.draw(&gpu, &mut graph, &scene, &full)?;
    let enlarged = r.read_back(&gpu)?;
    let jitter = r.motion_report().unwrap().jitter;
    let mut native = view(input, Color::BLACK)?;
    native.environment.temporal = None;
    native.projection = full.projection;
    native.environment.vectors = Some(Arc::new(MotionVectors { overlay: true, jitter, ..Default::default() }));
    r.draw(&gpu, &mut graph, &scene, &native)?;
    let reference = r.read_back(&gpu)?;
    // On reset the overlay mixes the grey scene with 55% white, with no direction ink.
    for (i, pixel) in reference.chunks_exact(4).enumerate() {
        let grey = if i % 99 >= 50 && i / 99 >= 28 { 184 } else { 144 };
        assert_eq!(pixel, [grey, grey, grey, 255], "1:1 pixel {i}");
    }
    let center = |i, axis: usize| ((2 * i + 1) * input[axis]) / (2 * display[axis]);
    for y in 0..display[1] {
        for x in 0..display[0] {
            let dst = (4 * (x + y * display[0])) as usize;
            let src = (4 * (center(x, 0) + center(y, 1) * input[0])) as usize;
            assert_eq!(enlarged[dst..dst + 4], reference[src..src + 4], "display pixel {x}, {y}");
        }
    }
    assert_eq!(enlarged.last_chunk::<4>(), Some(&[184, 184, 184, 255]));
    Ok(())
}

/// A wall that leans to both sides, so that the depth of a pixel tells which point it shows. Everything else follows
/// from the camera with a pencil.
#[test]
fn every_pixel_tells_where_its_point_is_and_where_it_was() -> Result<()> {
    const SMALL: [u32; 2] = [96, 54];
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = Renderer::new(&gpu, "no folder", Quality { size: SMALL, samples: 1, ..Default::default() })?;
    let mut v = view([192, 108], Color::BLACK)?;
    v.projection = Projection::Perspective { fov_y: 50. };
    let mut scene = Scene::new();
    let wall = Transform3D::new(Basis::from_euler(Vec3::new(0.5, 0.7, 0.)), Vec3::new(0.3, -0.2, -4.));
    let id = scene.add(Node::from(cuboid(Vec3::new(60., 60., 0.001))?).material(Material::new(Unshaded::default())));
    scene[id].transform = wall * Transform3D::new(Basis::IDENTITY, Vec3::new(0., 0., -0.0005));
    let half = (25f64).to_radians().tan();
    let slope = [half * 16. / 9., half];
    let (n, f) = (v.near, v.far);
    let shown = |camera: Transform3D, point: Vec3| {
        let seen = camera.affine_inverse() * point;
        let [x, y, z] = seen.to_array().map(f64::from);
        ([0.5 - 0.5 * x / (z * slope[0]), 0.5 + 0.5 * y / (z * slope[1])], -z)
    };
    // Still first, then to the side, forwards and turning.
    let way = [[0.; 4], [0.; 4], [0.05, 0., 0., 0.], [0.05, 0.03, -0.2, 0.], [0.02, 0.05, -0.25, 0.02]];
    let camera = way.map(|[x, y, z, turn]| {
        Transform3D::new(Basis::from_euler(Vec3::new(0.3 * turn, turn, 0.)), Vec3::new(x, y, z))
    });
    let mut farthest = [0f64; 2];
    let mut other = f64::MAX;
    for (i, now) in camera.into_iter().enumerate() {
        v.camera = now.into();
        r.draw(&gpu, &mut graph, &scene, &v)?;
        r.recorded_motion().unwrap().presented();
        let report = r.motion_report().unwrap();
        assert_eq!((report.index, report.reset), (i as u32, i == 0));
        assert!(report.jitter.iter().any(|v| *v != 0.));
        let mut turned = 0f64;
        for [x, y] in [[9, 7], [48, 27], [85, 11], [20, 45], [77, 40]] {
            let pixel = r.motion_pixel(&gpu, [x, y])?;
            // The point that the middle of this pixel shows, and its depth.
            let point = |sign: f64| {
                let [u, v] = [(x, 0), (y, 1)].map(|(p, i): (u32, usize)| {
                    (f64::from(p) + 0.5 - sign * f64::from(report.jitter[i])) / f64::from(SMALL[i])
                });
                let ray = Vec3::new(((2. * u - 1.) * slope[0]) as f32, ((1. - 2. * v) * slope[1]) as f32, -1.);
                let ray = now.basis * ray;
                let normal = wall.basis * Vec3::BACK;
                let point = now.origin + ray * (normal.dot(wall.origin - now.origin) / normal.dot(ray));
                let (_, far) = shown(now, point);
                (point, (n * f / far - n) / (f - n), [u, v])
            };
            let (at, depth, uv) = point(1.);
            farthest[0] = farthest[0].max((f64::from(pixel.depth) / depth - 1.).abs());
            turned = turned.max((point(-1.).1 / depth - 1.).abs());
            if i > 0 {
                let (before, _) = shown(camera[i - 1], at);
                for axis in 0..2 {
                    let moved = (uv[axis] - before[axis]) * f64::from(SMALL[axis]);
                    farthest[1] = farthest[1].max((f64::from(pixel.pixels[axis]) - moved).abs());
                }
            }
            assert_eq!(pixel.reactive, f32::from(i == 0));
        }
        other = other.min(turned);
    }
    println!("depth {} and vectors {} from the truth, another jitter {other}", farthest[0], farthest[1]);
    assert!(farthest[0] < 1e-4 && other > 1e-3, "{farthest:?} {other}");
    assert!(farthest[1] < 0.02, "{farthest:?} pixels");
    Ok(())
}

#[cfg(target_os = "macos")]
fn scaled(gpu: &Gpu, size: [u32; 2]) -> Result<Option<View>> {
    if let Err(fault) = agentengine_gpu::metalfx::Scaler::new(gpu, RENDER, size) {
        eprintln!("not tested: {fault}");
        return Ok(None);
    }
    let mut v = view(size, Color::rgb(0.65, 0.05, 0.02))?;
    v.environment.temporal.as_mut().unwrap().method = Method::MetalFx;
    Ok(Some(v))
}

#[cfg(target_os = "macos")]
#[test]
fn metalfx_keeps_two_views_apart_and_needs_no_shader_of_fsr() -> Result<()> {
    let gpu = Gpu::headless()?;
    let (Some(mut a), Some(b)) = (scaled(&gpu, DISPLAY)?, scaled(&gpu, [194, 110])?) else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 64)?;
    let scene = objects()?;
    let mut r = renderer(&gpu)?;
    r.load(&gpu, &scene, &a)?;
    r.load(&gpu, &scene, &b)?;
    r.finish_loading();
    let count = gpu.pipelines_made();
    let mut pictures: Vec<[Vec<u8>; 2]> = Vec::new();
    // The third picture of the second view follows one that nobody saw.
    for (i, samples) in [[1, 1], [2, 2], [3, 1], [1, 2]].into_iter().enumerate() {
        a.environment.temporal.as_mut().unwrap().cut = i == 3;
        let mut both = [None, None];
        for (k, v) in [&a, &b].into_iter().enumerate() {
            r.record(&gpu, &mut graph, &scene, v)?;
            let report = r.upscale().unwrap();
            assert_eq!((report.used, report.samples), (Some(Method::MetalFx), samples[k]), "{i} {k}");
            assert!(r.take_upscale_warning().is_none());
            both[k] = Some((r.output()?, r.recorded_motion().unwrap()));
        }
        assert!(r.costs().iter().all(|name| !name.starts_with("FSR")));
        graph.submit(&gpu)?.wait(&gpu)?;
        let mut k = 0;
        let both = both.map(|one| {
            let (image, frame) = one.unwrap();
            if [i, k] != [1, 1] {
                frame.presented();
            }
            k += 1;
            gpu.arrived(gpu.bring(image.texture())?)
        });
        let [left, right] = both;
        pictures.push([left?, right?]);
    }
    assert!(pictures[3][0] == pictures[0][0], "nothing is left after a cut");
    assert!(pictures[2][1] == pictures[0][1], "nor of a picture that nobody saw");
    assert!(pictures[1][0] != pictures[0][0] && pictures[3][1] == pictures[1][1]);
    assert_eq!(gpu.pipelines_made(), count);
    gpu.check()
}

#[cfg(target_os = "macos")]
#[test]
fn metalfx_falls_back_after_a_lost_recording_and_for_a_size_that_was_not_loaded() -> Result<()> {
    let gpu = Gpu::headless()?;
    let (Some(a), Some(b)) = (scaled(&gpu, DISPLAY)?, scaled(&gpu, [194, 110])?) else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let scene = objects()?;
    let mut r = renderer(&gpu)?;
    r.load(&gpu, &scene, &a)?;
    r.load(&gpu, &scene, &b)?;
    r.finish_loading();
    let draw = |r: &mut Renderer, graph: &mut Graph, v: &View| -> Result<(Option<Method>, Option<String>)> {
        r.record(&gpu, graph, &scene, v)?;
        let frame = r.recorded_motion().unwrap();
        graph.submit(&gpu)?.wait(&gpu)?;
        frame.presented();
        assert!(r.read_back(&gpu)?.chunks(4).any(|c| c[0] > 200));
        Ok((r.upscale().unwrap().used, r.take_upscale_warning().map(|w| w.cause)))
    };
    assert_eq!(draw(&mut r, &mut graph, &a)?, (Some(Method::MetalFx), None));
    assert_eq!(draw(&mut r, &mut graph, &b)?, (Some(Method::MetalFx), None));
    r.record(&gpu, &mut graph, &scene, &a)?;
    graph.begin(&gpu);
    let (used, warning) = draw(&mut r, &mut graph, &a)?;
    assert!(used.is_none() && warning.unwrap().contains("recorded and not drawn"));
    // It stays that way, and the other view goes on.
    assert_eq!(draw(&mut r, &mut graph, &a)?, (None, None));
    assert_eq!(draw(&mut r, &mut graph, &b)?, (Some(Method::MetalFx), None));
    r.resize(90, 51);
    let (used, warning) = draw(&mut r, &mut graph, &a)?;
    let warning = warning.unwrap();
    assert!(used.is_none() && warning.contains("90 by 51 to 173 by 98 was not prepared"), "{warning}");
    gpu.check()
}
