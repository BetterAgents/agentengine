//! Probe-only geometry, independent of the eye and of the bake kept on disk.
use agentengine_core::{Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{
    library::{Standard, cuboid},
    *,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

fn at(x: f32, y: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, y, z), ..Transform3D::IDENTITY }
}

struct Room {
    scene: Scene,
    view: View,
    door: NodeId,
    paint: Material,
    lamp: NodeId,
}

fn room() -> Result<Room> {
    let mut scene = Scene::new();
    let matte = |color| Material::new(Standard { albedo: color, metallic_specular: 0., ..Default::default() });
    let white = matte(Color::rgb(0.86, 0.86, 0.86));
    for (size, place) in [
        ([4.4, 0.2, 2.4], at(0., -0.1, 0.)),
        ([4.4, 0.2, 2.4], at(0., 2.1, 0.)),
        ([4.4, 2., 0.2], at(0., 1., -1.1)),
        ([4.4, 2., 0.2], at(0., 1., 1.1)),
        ([0.2, 2., 2.], at(-2.1, 1., 0.)),
        ([0.2, 2., 2.], at(2.1, 1., 0.)),
    ] {
        let id = scene.add(Node::from(cuboid(size.into())?).at(place).material(white.clone()));
        scene[id].layers = 1;
    }
    // Only the probe layer sees the door and the lamp. Any change in the
    // picture comes from indirect light. None of the points touch the door.
    let paint = matte(Color::rgb(0.85, 0.35, 0.15));
    let door = scene.add(Node::from(cuboid(Vec3::new(0.12, 2.1, 2.1))?).at(at(0., 1., 0.)).material(paint.clone()));
    let lamp = Light { energy: 4., range: 6., specular: 0., ..Default::default() };
    let lamp = scene.add(Node::from(lamp).at(at(-1.2, 1.6, -0.3)).casts(LampShadow::default()));
    scene[door].layers = 2;
    scene[lamp].layers = 2;
    let grid = ProbeGrid { center: Vec3::UP, size: Vec3::new(4., 2., 2.), spacing: 1. };
    let probes = Probes { grids: vec![grid], layers: 3, ..Default::default() };
    let view = View {
        layers: 1,
        camera: at(1.85, 1.1, 0.8).looking_at(Vec3::new(0.65, 0.4, -0.8), Vec3::UP).into(),
        environment: Environment {
            ambient_energy: 0.,
            probes: Some(Arc::new(probes)),
            rays: Some(Rays { probes: true, ..Default::default() }),
            ..Default::default()
        },
        ..Default::default()
    };
    Ok(Room { scene, view, door, paint, lamp })
}

fn hardware() -> Result<Option<Gpu>> {
    let gpu = Gpu::with_rays()?;
    if let Err(fault) = gpu.can_trace() {
        eprintln!("Skipping the hardware control. {fault}");
        assert!(!fault.fix.is_empty());
        return Ok(None);
    }
    Ok(Some(gpu))
}

fn loaded(gpu: &Gpu, scene: &Scene, view: &View, samples: u32) -> Result<Renderer> {
    let quality = Quality { size: [128, 96], samples, shadow_size: 64, ..Default::default() };
    let mut renderer = Renderer::new(gpu, "no folder", quality)?;
    renderer.load(gpu, scene, view)?;
    let made = gpu.pipelines_made();
    renderer.load(gpu, scene, view)?;
    renderer.finish_loading();
    assert_eq!(gpu.pipelines_made(), made);
    Ok(renderer)
}

fn draw(renderer: &mut Renderer, gpu: &Gpu, scene: &Scene, view: &View) -> Result<Vec<u8>> {
    let made = gpu.pipelines_made();
    renderer.draw(gpu, &mut Graph::new(gpu, 0)?, scene, view)?.0.wait(gpu)?;
    assert_eq!(gpu.pipelines_made(), made);
    renderer.read_back(gpu)
}

fn traced(renderer: &Renderer) -> ProbeReport {
    let report = renderer.probes().expect("submitted light");
    assert!(report.ray_revision.is_some(), "{:?}", report.ray_fault);
    assert_eq!(report.probes.len(), 16);
    assert_eq!(report.ray_queries, 16 * 1536);
    assert_eq!(report.blockers, 0);
    report
}

fn values(report: &ProbeReport) -> Vec<[f32; 3]> {
    report.probes.iter().map(|p| p.light.unwrap_or(Vec3::ZERO).to_array()).collect()
}

fn compare(drawn: &ProbeReport, current: &ProbeReport) {
    assert_eq!(drawn.points, current.points);
    for receiving in [false, true] {
        let mut sum = 0.;
        let mut error = 0.;
        let mut peak = 0f64;
        let mut lit = false;
        let mut count = 0;
        for (a, b) in drawn.probes.iter().zip(&current.probes) {
            assert_eq!(a.at, b.at);
            assert_eq!(a.light.is_none(), b.light.is_none());
            if receiving && a.at.x < 0. {
                continue;
            }
            let [r, g, blue] = a.light.unwrap_or(Vec3::ZERO).to_array().map(f64::from);
            let dark = 0.2126 * r + 0.7152 * g + 0.0722 * blue <= 1e-7;
            lit |= !dark;
            for (x, y) in [r, g, blue].into_iter().zip(b.light.unwrap_or(Vec3::ZERO).to_array().map(f64::from)) {
                assert!(x.is_finite() && y.is_finite() && x >= 0. && y >= 0.);
                let d = (x - y).abs();
                assert!(!dark || d <= 1e-6, "dark probe at {:?}, {x} vs {y}", a.at);
                sum += x;
                error += d;
                peak = peak.max(d);
                count += 1;
            }
        }
        assert!(count > 0);
        eprintln!(
            "receiving only {receiving}, mean {}, worst {peak}, absolute sum {error} of {sum}",
            error / f64::from(count)
        );
        assert!(!lit || error <= 0.05 * sum, "linear RGB error {}", error / sum);
    }
}

#[test]
fn ordinary_and_late_devices_keep_the_drawn_light_in_the_same_picture() -> Result<()> {
    let Room { mut scene, view, door, .. } = room()?;
    scene.set_probe_mover(door, true);
    let mut off = view.clone();
    off.environment.rays = None;
    let plain = Gpu::headless()?;
    for samples in [1, 4] {
        // The game adds probe-only copies when the setting is enabled
        // and drops them again when disabled. Neither may enter the bake.
        scene[door].layers = 0;
        let moving = scene.add(Node::from(Light { energy: 3., range: 5., ..Default::default() }).at(at(1., 1., 0.)));
        scene[moving].layers = 0;
        scene.set_probe_mover(moving, true);
        let mut r = loaded(&plain, &scene, &off, samples)?;
        let expected = draw(&mut r, &plain, &scene, &off)?;
        let original = values(&r.probes().unwrap());
        scene[door].layers = 2;
        scene[moving].layers = 2;
        let fallback = draw(&mut r, &plain, &scene, &view)?;
        assert_eq!(expected, fallback);
        assert_eq!(values(&r.probes().unwrap()), original);
        let report = r.probe_stats().unwrap();
        assert_eq!((report.ray_revision, report.ray_queries), (None, 0));
        assert!(!r.ray_report().unwrap().fault.as_ref().unwrap().fix.is_empty());
        scene.remove(moving);
        scene[door].layers = 0;
        assert_eq!(draw(&mut r, &plain, &scene, &off)?, expected);
        assert_eq!(r.probe_stats().unwrap().bakes, 1);
    }
    scene[door].layers = 2;
    let Some(gpu) = hardware()? else { return Ok(()) };
    // Prepare a ray scene but omit this consumer until after sealing.
    let mut scene_only = off.clone();
    scene_only.environment.rays = Some(Rays::default());
    let mut r = loaded(&gpu, &scene, &scene_only, 1)?;
    let expected = draw(&mut r, &gpu, &scene, &off)?;
    assert_eq!(draw(&mut r, &gpu, &scene, &view)?, expected);
    assert!(r.probe_stats().unwrap().ray_fault.unwrap().fix.contains("finish_loading"));
    Ok(())
}

#[derive(Default, Clone)]
struct Store(Arc<Mutex<HashMap<String, Vec<u8>>>>);

impl ProbeStore for Store {
    fn load(&self, name: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(name).cloned()
    }
    fn save(&self, name: &str, bytes: &[u8]) {
        self.0.lock().unwrap().insert(name.to_string(), bytes.to_vec());
    }
}

#[test]
fn an_unmarked_door_can_open_glow_close_and_disappear_without_replacing_the_bake() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, view, door, paint, .. } = room()?;
    let mut off = view.clone();
    off.environment.rays = None;
    let mut drawn = loaded(&gpu, &scene, &off, 1)?;
    let mut live = loaded(&gpu, &scene, &view, 1)?;
    let store = Store::default();
    live.keep_probes(Some(Box::new(store.clone())));
    draw(&mut live, &gpu, &scene, &off)?;
    let kept = store.0.lock().unwrap().clone();
    assert_eq!(kept.len(), 1);
    let mut check = |scene: &Scene| -> Result<_> {
        draw(&mut drawn, &gpu, scene, &off)?;
        let pixels = draw(&mut live, &gpu, scene, &view)?;
        let current = traced(&live);
        compare(&drawn.probes().unwrap(), &current);
        assert_eq!(current.bakes, 1);
        assert_eq!(*store.0.lock().unwrap(), kept);
        Ok((pixels, values(&current)))
    };
    let closed = check(&scene)?;
    scene[door].transform.origin.z = 0.85;
    let partial = check(&scene)?;
    assert_ne!(partial, closed);
    paint.edit::<Standard>(|p| {
        p.emission = Color::rgb(0., 0.6, 0.2);
        p.emission_energy = 3.;
    })?;
    assert_ne!(check(&scene)?, partial);
    paint.edit::<Standard>(|p| p.emission = Color::BLACK)?;
    assert_eq!(check(&scene)?, partial);
    scene[door].transform.origin.z = 0.;
    assert_eq!(check(&scene)?, closed);
    scene.remove(door);
    assert_ne!(check(&scene)?, closed);
    Ok(())
}

#[test]
fn a_camera_turn_reuses_light_and_only_a_surface_change_needs_new_primary_rays() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, mut view, door, lamp, .. } = room()?;
    scene.set_probe_mover(door, true);
    let mut r = loaded(&gpu, &scene, &view, 1)?;
    draw(&mut r, &gpu, &scene, &view)?;
    let first = traced(&r);
    let original = view.camera;
    view.camera = at(1.7, 1., 0.).looking_at(Vec3::new(1., 0., 0.), Vec3::UP).into();
    draw(&mut r, &gpu, &scene, &view)?;
    let same = r.probe_stats().unwrap();
    assert!(!same.changed);
    assert_eq!((same.ray_revision, same.ray_queries, same.updates), (first.ray_revision, 0, first.updates));
    view.camera = original;
    scene[lamp].transform.origin.z = 0.3;
    draw(&mut r, &gpu, &scene, &view)?;
    let moved = r.probes().unwrap();
    assert!(moved.changed);
    assert_eq!((moved.ray_revision, moved.ray_queries), (first.ray_revision, 0));
    assert_ne!(values(&moved), values(&first));
    let cover = Blocker { key: 77, place: at(1.5, 0.5, -0.5).into(), half: [0.2; 3], color: [0.5; 3] };
    view.environment.blockers = Some(Arc::new(vec![cover]));
    draw(&mut r, &gpu, &scene, &view)?;
    let blocked = r.probes().unwrap();
    assert_eq!((blocked.inside, blocked.blockers, blocked.ray_queries), (1, 1, 0));
    view.environment.blockers = None;
    draw(&mut r, &gpu, &scene, &view)?;
    let restored = r.probes().unwrap();
    assert_eq!(restored.ray_queries, 0);
    assert_eq!(values(&restored), values(&moved));
    Ok(())
}

#[test]
fn an_abandoned_view_an_immediate_inspection_and_two_out_of_order_submissions() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, view, door, .. } = room()?;
    scene.set_probe_mover(door, true);
    let mut r = loaded(&gpu, &scene, &view, 1)?;
    draw(&mut r, &gpu, &scene, &view)?;
    let closed = values(&traced(&r));
    scene[door].transform.origin.z = 0.95;
    {
        let mut abandoned = Graph::new(&gpu, 0)?;
        r.record(&gpu, &mut abandoned, &scene, &view)?;
        assert!(r.probes().is_none());
        let pending = r.probe_stats().unwrap();
        assert_eq!((pending.ray_revision, pending.ray_queries, pending.updates, pending.changed), (None, 0, 1, false));
    }
    draw(&mut r, &gpu, &scene, &view)?;
    let ajar = values(&traced(&r));
    assert_eq!(r.probe_stats().unwrap().updates, 2);
    assert_ne!(ajar, closed);
    scene[door].transform.origin.z = 0.;
    let mut earlier = Graph::new(&gpu, 0)?;
    r.record(&gpu, &mut earlier, &scene, &view)?;
    r.inspect_probes(true);
    let mut later = Graph::new(&gpu, 0)?;
    r.record(&gpu, &mut later, &scene, &view)?;
    assert_eq!(values(&traced(&r)), closed);
    later.submit(&gpu)?.wait(&gpu)?;
    r.inspect_probes(false);
    scene[door].transform.origin.z = 0.95;
    let mut latest = Graph::new(&gpu, 0)?;
    r.record(&gpu, &mut latest, &scene, &view)?;
    latest.submit(&gpu)?.wait(&gpu)?;
    earlier.submit(&gpu)?.wait(&gpu)?;
    assert_eq!(values(&traced(&r)), ajar);
    assert_eq!(r.probe_stats().unwrap().updates, 5);
    gpu.check()
}

#[cfg(feature = "models")]
#[test]
fn a_cutout_seen_only_by_probes_can_fail_and_recover_while_the_camera_keeps_its_scene() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, view, door, .. } = room()?;
    scene.set_probe_mover(door, true);
    let image = Texture::rgba8(2, 1, vec![255, 240, 16, 0, 255, 240, 16, 255])?;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[derive(Default, Clone)]
    struct Counted(models::CutLook, Arc<AtomicUsize>);
    impl Params for Counted {
        const SHADER: &'static str = models::CutLook::SHADER;
        fn fields(&self) -> Vec<(&'static str, Uniform)> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.fields()
        }
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let cut = Material::new(Counted(
        models::CutLook { albedo_texture: image.clone(), alpha_cut: 0.5, ..Default::default() },
        reads.clone(),
    ));
    scene[door].material_override = Some(cut.clone());
    let mut off = view.clone();
    off.environment.rays = None;
    for samples in [1, 4] {
        let mut r = loaded(&gpu, &scene, &view, samples)?;
        let expected = draw(&mut r, &gpu, &scene, &off)?;
        let initial = draw(&mut r, &gpu, &scene, &view)?;
        let first = values(&traced(&r));
        cut.edit::<Counted>(|p| p.0.uv_x.z = 0.5)?;
        draw(&mut r, &gpu, &scene, &view)?;
        assert_ne!(values(&traced(&r)), first);
        let target = Texture::target(2, 2)?;
        cut.edit::<Counted>(|p| p.0.albedo_texture = target)?;
        {
            let mut abandoned = Graph::new(&gpu, 0)?;
            r.record(&gpu, &mut abandoned, &scene, &view)?;
            assert!(r.probe_stats().unwrap().ray_fault.is_some());
        }
        let dropped = reads.load(Ordering::Relaxed);
        assert_eq!(draw(&mut r, &gpu, &scene, &view)?, expected);
        let fallback = r.probe_stats().unwrap();
        assert!(reads.load(Ordering::Relaxed) > dropped, "an abandoned failure was published");
        assert_eq!((fallback.ray_revision, fallback.ray_queries), (None, 0));
        let reason = fallback.ray_fault.unwrap();
        assert!(reason.cause.contains("render target") && !reason.fix.is_empty(), "{reason}");
        assert!(r.ray_report().unwrap().fault.is_none());
        let failed = reads.load(Ordering::Relaxed);
        assert_eq!(draw(&mut r, &gpu, &scene, &view)?, expected);
        assert_eq!(reads.load(Ordering::Relaxed), failed, "rebuilt a known bad probe scene");
        assert_eq!(r.probe_stats().unwrap().ray_fault.unwrap().cause, reason.cause);
        cut.edit::<Counted>(|p| {
            p.0.uv_x.z = 0.;
            p.0.albedo_texture = image.clone();
        })?;
        assert_eq!(draw(&mut r, &gpu, &scene, &view)?, initial);
        assert_eq!(values(&traced(&r)), first);
    }
    Ok(())
}

#[test]
fn the_first_export_is_drawn_and_a_file_can_light_a_different_live_pose() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, view, door, .. } = room()?;
    scene.set_probe_mover(door, true);
    let mut off = view.clone();
    off.environment.rays = None;
    let export = |view: &View| -> Result<_> {
        let mut r = loaded(&gpu, &scene, view, 1)?;
        let store = Store::default();
        r.keep_probes(Some(Box::new(store.clone())));
        draw(&mut r, &gpu, &scene, view)?;
        assert_eq!(r.probe_stats().unwrap().bakes, 1);
        Ok((store, r))
    };
    let (plain, _) = export(&off)?;
    let (store, r) = export(&view)?;
    let closed = values(&traced(&r));
    let expected = plain.0.lock().unwrap().clone();
    assert_eq!(expected.len(), 1);
    assert_eq!(*store.0.lock().unwrap(), expected);
    scene[door].transform.origin.z = 1.;
    let mut replay = loaded(&gpu, &scene, &view, 1)?;
    replay.keep_probes(Some(Box::new(store.clone())));
    draw(&mut replay, &gpu, &scene, &view)?;
    let report = traced(&replay);
    assert_eq!((report.bakes, report.seconds), (0, None));
    assert_ne!(values(&report), closed);
    scene[door].transform.origin.z = 0.;
    draw(&mut replay, &gpu, &scene, &view)?;
    assert_eq!(values(&traced(&replay)), closed);
    assert_eq!(*store.0.lock().unwrap(), expected);
    Ok(())
}

// A red camera panel and a distinct copy on the probe layers, just as for
// a game mesh. Even changing one row costs more than the streaming allowance.
fn panel(scene: &mut Scene, z: f32) -> Result<NodeId> {
    let mesh = cuboid(Vec3::new(0.12, 2.1, 2.1))?;
    let red = Material::new(library::Unshaded { albedo: Color::rgb(1., 0., 0.) });
    let id = scene.add(Node::from(MultiMesh::new(mesh, copies(z))).material(red));
    scene[id].layers = 4;
    scene.set_cell(id, Some(DrawCell { name: "door".into(), door: true }));
    Ok(id)
}

fn copies(z: f32) -> Vec<Instance> {
    [z, 5.].map(|z| Instance { transform: at(0., 1., z), ..Default::default() }).to_vec()
}

fn slide(scene: &mut Scene, id: NodeId, z: f32) {
    let Content::MultiMesh(all) = &mut scene[id].content else { unreachable!() };
    all.instances = copies(z);
}

fn stream(gpu: &Gpu, scene: &Scene, view: &View, samples: u32) -> Result<Renderer> {
    let quality = Quality { size: [128, 96], samples, shadow_size: 64, ..Default::default() };
    let mut r = Renderer::new(gpu, "no folder", quality)?;
    r.load_cells(gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
    assert!(r.stream_cells(gpu, scene, &[view], true)?);
    r.load(gpu, scene, view)?;
    r.finish_loading();
    Ok(r)
}

fn picture(
    r: &mut Renderer,
    gpu: &Gpu,
    scene: &Scene,
    view: &View,
    exact: bool,
) -> Result<([u8; 3], u64, ProbeReport)> {
    assert_eq!(r.stream_cells(gpu, scene, &[view], exact)?, exact);
    if !exact {
        assert!(r.streamed().unwrap().all.uploaded <= 16);
    }
    let image = draw(r, gpu, scene, view)?;
    let at = (48 * 128 + 64) * 4;
    let report = r.probes().unwrap();
    let camera = r.ray_report().map_or(0, |r| r.revision);
    assert_eq!(report.ray_revision.is_some(), view.environment.rays.is_some(), "{:?}", report.ray_fault);
    Ok((image[at..at + 3].try_into().unwrap(), camera, report))
}

#[test]
fn a_box_follows_its_panel_and_only_unbound_light_moves_during_the_upload() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    for samples in [1, 4] {
        let Room { mut scene, mut view, door, lamp, .. } = room()?;
        scene.remove(door);
        let id = panel(&mut scene, 0.)?;
        let mut source =
            Node::from(Light { energy: 2., range: 5., color: Color::rgb(0.1, 0.1, 1.), ..Default::default() });
        source.layers = 1 | 2;
        let blue = scene.add(source.at(at(-1., 1.1, 0.4)));
        scene.set_probe_mover(blue, true);
        view.camera = at(1.7, 1., 0.).looking_at(Vec3::UP, Vec3::UP).into();
        view.layers = 1 | 4;
        let wall = |z| Blocker { key: 7, place: at(0., 1., z).into(), half: [0.06, 1.05, 1.05], color: [0.5; 3] };
        view.environment.blocker_panels = Some(Arc::new(HashMap::from([(7, id)])));
        view.environment.blockers = Some(Arc::new(vec![wall(0.)]));
        let mut r = stream(&gpu, &scene, &view, samples)?;
        let (red, camera, closed) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_eq!(red, [255, 0, 0]);
        assert_eq!((closed.nodes, closed.lamps, closed.blockers, closed.ray_queries), (6, 2, 1, 16 * 1536));
        let dark = values(&closed);
        slide(&mut scene, id, 1.45);
        view.environment.blockers = Some(Arc::new(vec![wall(1.45)]));
        scene[blue].transform.origin.x = 1.;
        let (still, held, old) = picture(&mut r, &gpu, &scene, &view, false)?;
        assert_eq!((still, held, old.updates, old.ray_queries), (red, camera, closed.updates, 0));
        assert_eq!(values(&old), dark);

        // Neither the independent probe lamp nor a box without a panel
        // should wait for a replacement of the camera's own lamp rows.
        scene[lamp].transform.origin.x = 1.2;
        let (_, _, lit) = picture(&mut r, &gpu, &scene, &view, false)?;
        assert_ne!(values(&lit), dark);
        let other = Blocker { key: 8, place: at(1.5, 0.5, -0.5).into(), half: [0.2; 3], color: [0.5; 3] };
        view.environment.blockers = Some(Arc::new(vec![wall(1.45), other]));
        let (_, _, covered) = picture(&mut r, &gpu, &scene, &view, false)?;
        assert_eq!((covered.blockers, covered.inside, covered.ray_queries), (2, 1, 0));
        scene[lamp].transform.origin.x = -1.2;
        view.environment.blockers = Some(Arc::new(vec![wall(1.45)]));
        assert_eq!(values(&picture(&mut r, &gpu, &scene, &view, false)?.2), dark);
        let (open, adopted, bright) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_ne!(open, red);
        assert_ne!(adopted, camera);
        assert_ne!(values(&bright), dark);
        assert_eq!((bright.blockers, bright.nodes, bright.ray_queries), (1, 6, 0));
        assert_eq!(bright.ray_revision, closed.ray_revision);
        scene.remove(id);
        view.environment.blockers = None;
        view.environment.blocker_panels = None;
        let (_, _, gone) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_eq!(gone.blockers, 0);
        let next = panel(&mut scene, 0.)?;
        view.environment.blocker_panels = Some(Arc::new(HashMap::from([(7, next)])));
        view.environment.blockers = Some(Arc::new(vec![wall(0.)]));
        let (_, _, waiting) = picture(&mut r, &gpu, &scene, &view, false)?;
        assert_eq!(waiting.blockers, 0);
        assert_eq!(values(&waiting), values(&gone));
        let (again, _, back) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_eq!((again, back.blockers), (red, 1));
    }
    Ok(())
}

#[test]
fn an_unmarked_copy_and_its_lamp_wait_for_their_owners_even_on_a_new_grid() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    for moving in [false, true] {
        let Room { mut scene, mut view, door, lamp, paint } = room()?;
        let panel_id = panel(&mut scene, 0.)?;
        let tied = |scene: &mut Scene, owner, z| {
            let Content::MultiMesh(all) = &scene[owner].content else { unreachable!() };
            let mut node = Node::from(MultiMesh::new(all.mesh.clone(), copies(z))).material(paint.clone());
            node.layers = 2;
            let copy = scene.add(node);
            scene.set_probe_mover(copy, moving);
            scene.set_probe_owner(copy, Some(owner));
            copy
        };
        scene.remove(door);
        let copy = tied(&mut scene, panel_id, 0.);
        // Housing distance can put the lamp on a separate probe-only node.
        let Content::Light(source) = scene[lamp].content else { unreachable!() };
        let physical = scene.add(Node::from(source).at(scene[lamp].transform));
        scene[physical].layers = 4;
        scene.set_probe_owner(lamp, Some(physical));
        scene.set_probe_mover(lamp, true);
        view.layers = 1 | 4;
        view.camera = at(1.7, 1., 0.).looking_at(Vec3::UP, Vec3::UP).into();
        let mut r = stream(&gpu, &scene, &view, 1)?;
        let mut other = view.clone();
        Arc::make_mut(other.environment.probes.as_mut().unwrap()).grids[0].center.x = 0.025;
        let mut off = other.clone();
        off.environment.rays = None;
        let baked = values(&picture(&mut r, &gpu, &scene, &off, true)?.2);
        // Activation after an off picture can require new eye and probe
        // acceleration structures in the very same recording.
        let reference = values(&picture(&mut r, &gpu, &scene, &other, true)?.2);
        assert!(reference.iter().flatten().sum::<f32>() > 1.);
        let (pixel, camera, shut) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_eq!((pixel, shut.nodes, shut.lamps, shut.blockers), ([255, 0, 0], 7, 1, 0));
        slide(&mut scene, panel_id, 1.45);
        slide(&mut scene, copy, 1.45);
        paint.edit::<Standard>(|p| p.emission = Color::rgb(0.6, 0.2, 0.))?;
        scene[lamp].transform.origin.z = 0.6;
        scene[physical].transform.origin.z = 0.6;
        let (same, held, waiting) = picture(&mut r, &gpu, &scene, &view, false)?;
        assert_eq!((same, held, waiting.ray_queries), (pixel, camera, 0));
        assert_eq!(values(&waiting), values(&shut));
        assert_eq!(values(&picture(&mut r, &gpu, &scene, &other, false)?.2), reference);
        assert_eq!(values(&picture(&mut r, &gpu, &scene, &off, false)?.2), baked);

        // Removal and reuse of the same slots must not change even a
        // newly built atlas while the old draw list is on screen.
        assert!(scene.remove(copy) && scene.remove(panel_id));
        let next = panel(&mut scene, 1.45)?;
        let replacement = tied(&mut scene, next, 1.45);
        assert_ne!(copy, replacement);
        assert_eq!(values(&picture(&mut r, &gpu, &scene, &view, false)?.2), values(&shut));
        let (open, adopted, lit) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_ne!(open, pixel);
        assert_ne!(adopted, camera);
        assert_ne!(values(&lit), values(&shut));
        assert_eq!((lit.nodes, lit.ray_queries), (7, 16 * 1536));
        assert!(scene.remove(next) && scene.remove(replacement));
        let (_, _, empty) = picture(&mut r, &gpu, &scene, &view, true)?;
        assert_eq!(empty.nodes, 6);
        let arriving = panel(&mut scene, 0.)?;
        tied(&mut scene, arriving, 0.);
        let (_, _, new) = picture(&mut r, &gpu, &scene, &view, false)?;
        assert_eq!((new.nodes, values(&new)), (6, values(&empty)));
        assert_eq!(picture(&mut r, &gpu, &scene, &view, true)?.2.nodes, 7);
    }
    Ok(())
}

#[test]
fn a_lamp_in_a_cell_lights_the_probes_as_one_outside_once_the_cell_is_there() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, mut view, door, lamp, .. } = room()?;
    scene.remove(door);
    scene[lamp].layers = 1 | 2;
    view.layers = 1 | 4;
    // The probes do not see the panels, so only the lamp can change their light.
    panel(&mut scene, 0.)?;
    let mut r = stream(&gpu, &scene, &view, 1)?;
    let (_, _, outside) = picture(&mut r, &gpu, &scene, &view, true)?;
    assert_eq!(outside.lamps, 1);
    assert!(values(&outside).iter().flatten().sum::<f32>() > 1.);
    let hall = Some(DrawCell { name: "hall".into(), door: false });
    let arriving = panel(&mut scene, 0.5)?;
    scene.set_cell(arriving, hall.clone());
    scene.set_cell(lamp, hall);
    let (_, _, waiting) = picture(&mut r, &gpu, &scene, &view, false)?;
    assert_eq!((waiting.lamps, values(&waiting).iter().flatten().sum::<f32>()), (0, 0.));
    let (_, _, inside) = picture(&mut r, &gpu, &scene, &view, true)?;
    assert_eq!((inside.lamps, values(&inside)), (1, values(&outside)));
    Ok(())
}

/// What the probes see and the light they give, for a second opinion from a renderer that has just begun.
fn afresh(gpu: &Gpu, scene: &Scene, view: &View) -> Result<ProbeReport> {
    let mut r = loaded(gpu, scene, view, 1)?;
    draw(&mut r, gpu, scene, view)?;
    let report = traced(&r);
    assert_eq!((report.ray_points, report.ray_traced), (Some(16), Some(16 * 1536)));
    Ok(report)
}

#[test]
fn a_window_traces_only_what_can_see_a_moving_mesh_and_all_else_starts_afresh() -> Result<()> {
    agentengine_testkit::at_night!();
    let Some(gpu) = hardware()? else { return Ok(()) };
    for window in [false, true] {
        let Room { mut scene, mut view, door, paint, .. } = room()?;
        // No ray ends on an edge of the room, where a card may take either face.
        let grid = ProbeGrid { center: Vec3::new(0.0137, 1.0071, -0.0053), size: Vec3::new(4., 2., 2.), spacing: 1. };
        view.environment.probes = Some(Arc::new(Probes { grids: vec![grid], layers: 3, ..Default::default() }));
        // The stored bake never needs them, so a window has nothing to wait for.
        let mover = scene.add(Node::from(cuboid(Vec3::splat(0.3))?).at(at(20., 1., 0.)).material(paint.clone()));
        scene[mover].layers = 2;
        scene.set_probe_mover(mover, true);
        scene.set_probe_mover(door, true);
        let mut r = loaded(&gpu, &scene, &view, 1)?;
        draw(&mut r, &gpu, &scene, &view)?;
        assert_eq!(traced(&r).ray_points, Some(16));
        r.wait_for_probes(!window);
        let mut check = |scene: &Scene, points: usize, what: &str| -> Result<()> {
            draw(&mut r, &gpu, scene, &view)?;
            let (now, fresh) = (traced(&r), afresh(&gpu, scene, &view)?);
            if window {
                assert_eq!(now.ray_points, Some(points), "{what}");
                assert!(now.ray_traced.unwrap() < 16 * 1536 / 2 || points == 16, "{:?}, {what}", now.ray_traced);
            } else {
                assert_eq!((now.ray_points, now.ray_traced), (Some(16), Some(16 * 1536)), "{what}");
            }
            assert_eq!(values(&now), values(&fresh), "{what}, window {window}");
            Ok(())
        };
        // Behind the walls of the closed room, then in either half of it. The door keeps the halves apart.
        for (x, z, points) in
            [(21., 0., 0), (900., 4., 0), (1.2, 0.2, 8), (1.1, 0.2, 8), (-1.1, 0.2, 16), (-1.2, 0.1, 8)]
        {
            scene[mover].transform = at(x, 1., z);
            check(&scene, points, &format!("at {x}, {z}"))?;
        }
        // One that goes, those that come and what shines in its place are changes as well, and only there.
        scene.remove(mover);
        check(&scene, 8, "gone")?;
        for i in 0..30 {
            let node = Node::from(cuboid(Vec3::splat(0.05))?).at(at(1.2, 0.3 + 0.05 * i as f32, 0.3));
            let id = scene.add(node.material(paint.clone()));
            scene[id].layers = 2;
            scene.set_probe_mover(id, true);
        }
        check(&scene, 8, "thirty more")?;
        // The door has the same paint, and every point sees it.
        paint.edit::<Standard>(|p| p.emission = Color::rgb(0.2, 0.4, 0.1))?;
        check(&scene, 16, "another paint")?;
        scene[door].transform.origin.z = 1.2;
        check(&scene, 16, "an open door")?;
        draw(&mut r, &gpu, &scene, &view)?;
        let still = r.probes().unwrap();
        assert_eq!((still.ray_queries, still.ray_points, still.ray_traced), (0, Some(0), Some(0)));
        // A picture that waits takes nothing over from a window.
        r.wait_for_probes(true);
        draw(&mut r, &gpu, &scene, &view)?;
        let shot = r.probes().unwrap();
        assert_eq!(shot.ray_points, Some(if window { 16 } else { 0 }));
        assert_eq!(values(&shot), values(&afresh(&gpu, &scene, &view)?));
    }
    Ok(())
}

#[test]
fn a_view_that_cannot_build_the_probe_scene_leaves_the_next_one_its_rays() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, view, door, .. } = room()?;
    // Only the probes see this shader, so only a view that asks for their rays loads it.
    // The stored bake must not need it either, or the fallback could not draw.
    scene.set_probe_mover(door, true);
    scene[door].material_override = Some(Material::new(library::Unshaded { albedo: Color::rgb(0.2, 0.6, 0.3) }));
    let mut other = view.clone();
    other.environment.ambient_along = [Vec3::splat(0.01); 3];
    let mut plain = other.clone();
    plain.environment.rays = Some(Rays::default());
    let quality = Quality { size: [128, 96], samples: 1, shadow_size: 64, ..Default::default() };
    let mut r = Renderer::new(&gpu, "no folder", quality)?;
    r.load(&gpu, &scene, &plain)?;
    r.load(&gpu, &scene, &view)?;
    r.finish_loading();
    draw(&mut r, &gpu, &scene, &other)?;
    let fault = r.probe_stats().unwrap().ray_fault.expect("the shader is missing for this target");
    assert!(!fault.fix.is_empty(), "{fault}");
    draw(&mut r, &gpu, &scene, &view)?;
    assert_eq!(values(&traced(&r)), values(&afresh(&gpu, &scene, &view)?));
    Ok(())
}

#[test]
fn too_many_copies_name_the_limit_and_keep_the_drawn_light() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, view, door, paint, .. } = room()?;
    let mut off = view.clone();
    off.environment.rays = None;
    // Six walls, the door and these are one more than the limit.
    let dust = (0..19_994).map(|i| Instance { transform: at(50. + i as f32, 0., 0.), ..Default::default() }).collect();
    let dust = scene.add(Node::from(MultiMesh::new(cuboid(Vec3::splat(0.1))?, dust)).material(paint));
    scene[dust].layers = 2;
    let mut r = loaded(&gpu, &scene, &view, 1)?;
    let expected = draw(&mut r, &gpu, &scene, &off)?;
    assert_eq!(draw(&mut r, &gpu, &scene, &view)?, expected);
    let report = r.probe_stats().unwrap();
    assert_eq!((report.ray_revision, report.ray_queries), (None, 0));
    let fault = report.ray_fault.unwrap();
    assert!(fault.cause.contains("20001") && fault.cause.contains("20000"), "{fault}");
    assert!(fault.fix.contains("Probes::layers"), "{fault}");
    scene.remove(door);
    draw(&mut r, &gpu, &scene, &view)?;
    assert!(r.probe_stats().unwrap().ray_revision.is_some());
    Ok(())
}

#[test]
fn one_light_serves_every_view_until_the_map_or_the_setting_changes() -> Result<()> {
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { scene, view, .. } = room()?;
    let mut off = view.clone();
    off.environment.rays = None;
    let mut second = view.clone();
    second.target = Target::Texture(Texture::target(64, 64)?);
    let mut r = loaded(&gpu, &scene, &view, 1)?;
    r.load(&gpu, &scene, &second)?;
    draw(&mut r, &gpu, &scene, &view)?;
    let first = traced(&r);
    for (size, view) in [([128, 96], &second), ([200, 120], &view), ([200, 120], &second), ([128, 96], &view)] {
        r.resize(size[0], size[1]);
        draw(&mut r, &gpu, &scene, view)?;
        let now = r.probes().unwrap();
        assert_eq!((now.ray_revision, now.ray_queries), (first.ray_revision, 0));
        assert_eq!(values(&now), values(&first));
    }
    draw(&mut r, &gpu, &scene, &off)?;
    assert_eq!(r.probe_stats().unwrap().ray_revision, None);
    draw(&mut r, &gpu, &scene, &view)?;
    let again = traced(&r);
    assert_eq!((again.ray_points, values(&again)), (Some(16), values(&first)));
    // Another map with the same grid keeps nothing of the last one.
    let Room { scene: mut next, view, door, .. } = room()?;
    next.remove(door);
    draw(&mut r, &gpu, &next, &view)?;
    let other = traced(&r);
    assert_ne!(values(&other), values(&first));
    assert_eq!(values(&other), values(&afresh(&gpu, &next, &view)?));
    Ok(())
}

#[test]
fn bounces_of_many_points_take_every_other_ray_and_stay_near_the_drawn_bake() -> Result<()> {
    agentengine_testkit::at_night!();
    let Some(gpu) = hardware()? else { return Ok(()) };
    let Room { mut scene, mut view, door, .. } = room()?;
    // 432 points. The fewer rays start at 257.
    let grid = ProbeGrid { center: Vec3::UP, size: Vec3::new(4., 2., 2.), spacing: 0.334 };
    view.environment.probes = Some(Arc::new(Probes { grids: vec![grid], layers: 3, ..Default::default() }));
    for z in [0., 0.3, 1.] {
        scene[door].transform = at(0., 1., z);
        let report = |view: &View| -> Result<ProbeReport> {
            let mut r = loaded(&gpu, &scene, view, 1)?;
            draw(&mut r, &gpu, &scene, view)?;
            Ok(r.probes().expect("submitted light"))
        };
        let now = report(&view)?;
        assert_eq!((now.points, now.rays, now.bounce_rays), (432, 1536, 768));
        assert_eq!(now.ray_queries, 432 * 1536);
        let env = Environment { rays: None, ..view.environment.clone() };
        compare(&report(&View { environment: env, ..view.clone() })?, &now);
    }
    Ok(())
}
