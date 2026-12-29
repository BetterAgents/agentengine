//! Reconstruction in the ordinary render graph, on a headless device.
use agentengine_core::{Color, Result, Vec3};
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
                used: Method::Fsr,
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
