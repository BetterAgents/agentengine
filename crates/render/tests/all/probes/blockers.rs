//! The lamp and the reference door are seen by the probes alone. All the light in the picture is thrown light.
use super::*;

fn floor() -> View {
    let probes = around(Vec3::new(8., 3., 4.), 1.);
    // Stay over the receiving floor. The reference mesh is invisible to the camera, so a
    // wider picture through the opening also shows the bright floor of the other room.
    let mut v = view([2., 1.2, 0.2], [2., 0., 0.], 0., probes);
    v.layers = 1;
    v.environment.ambient_energy = 0.;
    v
}

fn door(open: f32) -> Blocker {
    let [r, g, b, _] = white().srgb_to_linear().to_array();
    Blocker { key: 17, place: at(0., 1., open * 1.04).into(), half: [0.1, 1.012, 0.512], color: [r, g, b] }
}

fn with(v: &View, boxes: &[Blocker]) -> View {
    let mut live = v.clone();
    live.environment.blockers = Some(Arc::new(boxes.to_vec()));
    live
}

fn two_rooms() -> Result<Rooms> {
    let mut own = rooms(true, 0.)?;
    own.scene[own.lamp].layers = 2;
    Ok(own)
}

fn receiving(report: &ProbeReport) -> Vec<f32> {
    report.probes.iter().filter(|p| p.at.x > 0.1).flat_map(|p| p.light.unwrap_or(Vec3::ZERO).to_array()).collect()
}

#[test]
fn a_moving_door_has_the_light_of_a_fresh_bake_of_its_mesh() -> Result<()> {
    let (mut live, mut reference) = (Stage::new()?, Stage::new()?);
    let own = two_rooms()?;
    let view = floor();
    let mut light = Vec::new();
    let mut images = Vec::new();
    for open in [1., 0.5, 0.] {
        let b = door(open);
        let picture = live.draw(&own.scene, &with(&view, &[b]))?;
        let report = live.report();
        assert_eq!((report.blockers, report.bakes, report.rays), (1, 1, 1536));
        assert_eq!(report.bounce_rays, 1536);
        let now = receiving(&report);
        assert!(!now.is_empty());
        light.push(now.iter().sum::<f32>());
        images.push(mean(&picture));

        // Start with a separate still scene and an actual mesh in the opening.
        let mut other = two_rooms()?;
        let mut leaf =
            Node::from(cuboid(Vec3::from(b.half) * 2.)?).material(paint(white())).at(at(0., 1., open * 1.04));
        leaf.layers = 2;
        other.scene.add(leaf);
        let expected = reference.draw(&other.scene, &view)?;
        let full = receiving(&reference.report());
        assert_eq!(now.len(), full.len());
        let sum = full.iter().sum::<f32>();
        let errors = now.iter().zip(&full).map(|(a, b)| (a - b).abs());
        if sum <= 1e-7 * full.len() as f32 {
            assert!(errors.fold(0., f32::max) <= 1e-6);
            assert_eq!((most(&expected), most(&picture)), (0, 0));
        } else {
            let error = errors.sum::<f32>() / sum;
            assert!(error < 0.10, "door at {open}, relative error in linear light {error}");
        }
    }
    for levels in [&light, &images] {
        assert!(levels[0] > levels[1] && levels[1] > levels[2], "{levels:?}");
    }
    let open = live.draw(&own.scene, &with(&view, &[door(1.)]))?;
    assert_eq!(mean(&open), images[0]);
    Ok(())
}

#[test]
fn a_wall_and_a_lamp_change_the_white_floor_in_the_same_picture() -> Result<()> {
    let mut stage = Stage::new()?;
    let mut own = two_rooms()?;
    light_of(&mut own.scene, own.lamp).energy = 0.5;
    let mut v = floor();
    v.camera = at(-1.6, 1.5, 0.2).looking_at(Vec3::new(-1.6, 0., 0.), Vec3::UP).into();
    let mut wall = Blocker { place: at(-2.2, 1.5, 0.).into(), half: [0.1, 1.5, 2.], color: [0.8; 3], key: 1 };
    let grey = stage.draw(&own.scene, &with(&v, &[wall]))?;
    wall.color = [0.8, 0.001, 0.001];
    let red = with(&v, &[wall]);
    let tinted = stage.draw(&own.scene, &red)?;
    let excess = |image: &[[u8; 3]]| image.iter().map(|p| i32::from(p[0]) - i32::from(p[2])).sum::<i32>();
    assert!(excess(&tinted) > excess(&grey) + tinted.len() as i32, "{}", excess(&tinted));
    wall.place.origin[0] = -3.75;
    let away = stage.draw(&own.scene, &with(&v, &[wall]))?;
    assert!(excess(&away) < excess(&tinted));
    assert_eq!(stage.draw(&own.scene, &red)?, tinted);
    let before = stage.report().updates;
    assert_eq!(stage.draw(&own.scene, &red)?, tinted);
    assert_eq!((stage.report().updates, stage.report().changed), (before, false));
    light_of(&mut own.scene, own.lamp).energy = 0.;
    assert_eq!(most(&stage.draw(&own.scene, &red)?), 0);
    light_of(&mut own.scene, own.lamp).energy = 0.5;
    assert_eq!(stage.draw(&own.scene, &red)?, tinted);
    own.scene[own.lamp].transform.origin.x = -3.;
    assert!(mean(&stage.draw(&own.scene, &red)?) < mean(&tinted));
    assert_eq!((stage.report().bakes, stage.report().updates), (1, before + 3));
    Ok(())
}

#[test]
fn two_directions_keep_their_colors_in_both_grids() -> Result<()> {
    let mut stage = Stage::new()?;
    let mut scene = Scene::new();
    scene.add(block([-4., -0.2, -3.], [4., 0., 3.], white())?);
    let mut v = with(&floor(), &[door(0.)]);
    let broad = ProbeGrid { center: Vec3::new(1., 1., 0.), size: Vec3::new(4., 2., 4.), spacing: 1. };
    // Both grids alone fit the full budget. Together they take every other ray on later bounces.
    let fine = ProbeGrid { center: Vec3::new(-1., 1., 0.), size: Vec3::new(3., 2., 5.), spacing: 0.5 };
    v.environment.probes = Some(Arc::new(Probes { grids: vec![broad, fine], ..Default::default() }));
    let [left, right] = [-1., 1.].map(|x| Vec3::new(x, 1., -1.));
    v.environment.probe_suns = vec![left, right];
    let mut draw = |red, blue| -> Result<_> {
        let source = |to: Vec3, color, energy| Directional {
            pose: Transform3D::IDENTITY.looking_at(-to, Vec3::UP).into(),
            color,
            energy,
            ..Default::default()
        };
        v.environment.sun = Some(source(left, Color::rgb(1., 0., 0.), red));
        v.environment.fill = Some(source(right, Color::rgb(0., 0., 1.), blue));
        stage.draw(&scene, &v)?;
        let report = stage.report();
        assert_eq!((report.bakes, report.points), (1, 272));
        assert_eq!((report.rays, report.bounce_rays), (1536, 768));
        Ok(report.probes.into_iter().map(|p| p.light.unwrap_or_default()).collect::<Vec<_>>())
    };
    let both = draw(1., 1.)?;
    let red = draw(1., 0.)?;
    let blue = draw(0., 1.)?;
    for group in [&both[..32], &both[32..]] {
        assert!(group.iter().any(|light| light.x > 0. && light.z > 0.));
    }
    for ((total, red), blue) in both.iter().zip(red).zip(blue) {
        assert_eq!(*total, red + blue);
        assert_eq!((red.z, blue.x), (0., 0.));
    }
    assert_eq!(draw(1., 1.)?, both);
    Ok(())
}

#[test]
fn empty_boxes_are_exact_and_the_pose_never_enters_the_file() -> Result<()> {
    let files = Files::default();
    let (own, v) = (two_rooms()?, floor());
    let empty = with(&v, &[]);
    let mut previous = None;
    for samples in [1, 4] {
        let mut stage = Stage::with(samples)?;
        stage.renderer.keep_probes(Some(Box::new(files.clone())));
        stage.renderer.load(&stage.gpu, &own.scene, &empty)?;
        stage.renderer.finish_loading();
        let made = stage.gpu.pipelines_made();
        // Start live, including when only the static data was saved in a previous run.
        let half = stage.draw(&own.scene, &with(&v, &[door(0.5)]))?;
        let before = files.0.lock().unwrap().clone();
        assert_eq!(before.len(), 1);
        assert_eq!(stage.report().bakes, u64::from(samples == 1));
        assert_ne!(stage.draw(&own.scene, &with(&v, &[door(0.)]))?, half);
        assert_eq!(stage.draw(&own.scene, &with(&v, &[door(0.5)]))?, half);
        assert_eq!(*files.0.lock().unwrap(), before);
        let bare = stage.draw(&own.scene, &v)?;
        assert_eq!(stage.draw(&own.scene, &empty)?, bare);
        assert_eq!(stage.report().blockers, 0);
        assert_eq!(stage.gpu.pipelines_made(), made);
        let now = receiving(&stage.report());
        if let Some(previous) = &previous {
            assert_eq!(&now, previous);
        }
        previous = Some(now);
    }
    Ok(())
}

#[test]
fn an_abandoned_view_leaves_no_live_light_and_the_overlay_updates_only_once() -> Result<()> {
    let (own, v) = (two_rooms()?, floor());
    let mut stage = Stage::new()?;
    let open = with(&v, &[door(1.)]);
    let shut = with(&v, &[door(0.)]);
    let a = stage.draw(&own.scene, &open)?;
    stage.renderer.record(&stage.gpu, &mut stage.graph, &own.scene, &shut)?;
    assert!(stage.renderer.probes().is_none());
    assert!(stage.renderer.probe_stats().unwrap().probes.is_empty());
    stage.graph.begin(&stage.gpu);
    assert_eq!(most(&stage.draw(&own.scene, &shut)?), 0);
    let before = stage.report().updates;
    stage.renderer.inspect_probes(true);
    stage.renderer.record(&stage.gpu, &mut stage.graph, &own.scene, &open)?;
    assert!(receiving(&stage.report()).iter().any(|v| *v > 0.));
    stage.graph.submit(&stage.gpu)?.wait(&stage.gpu)?;
    assert_eq!(stage.draw(&own.scene, &open)?, a);
    assert_eq!(stage.report().updates, before + 1);
    Ok(())
}

#[test]
fn a_box_needs_a_place_in_a_grid_and_the_view_has_a_limit() {
    let v = floor();
    assert!(with(&v, &[door(0.); Blocker::MAX]).check().is_ok());
    let too_many = with(&v, &[door(0.); Blocker::MAX + 1]).check().unwrap_err();
    assert!(too_many.fix.contains("64"));
    let b = door(8.);
    let away = with(&v, &[b]).check().unwrap_err();
    assert!(away.cause.contains("17") && away.cause.contains("outside"));
    for invalid in [
        Blocker { half: [1., 0., 1.], ..door(0.) },
        Blocker { color: [f32::NAN; 3], ..door(0.) },
        Blocker { place: Pose { axes: [[1.; 3]; 3], ..Default::default() }, ..door(0.) },
    ] {
        assert!(!with(&v, &[invalid]).check().unwrap_err().fix.is_empty());
    }
    assert!(with(&View::default(), &[door(0.)]).check().is_err());
    // The world-aligned bounds reach the corner of the grid but the thin diagonal leaf misses it.
    let turn = agentengine_core::Basis::from_axis_angle(Vec3::UP, std::f64::consts::FRAC_PI_4);
    let corner = |d: f32| Blocker {
        place: Transform3D::new(turn, Vec3::new(4. + d, 1.5, 2. + d)).into(),
        half: [1., 1., 0.05],
        ..door(0.)
    };
    assert!(with(&v, &[corner(0.25)]).check().is_err());
    assert!(with(&v, &[corner(0.01)]).check().is_ok());
}

#[test]
fn the_same_pose_has_the_same_pixels_in_another_process() -> Result<()> {
    use std::{
        io::{Read, Write},
        process::{Command, Stdio},
    };
    const CHILD: &str = "AGENTENGINE_COMPARE_DOOR";
    let pixels = {
        let mut stage = Stage::new()?;
        let own = two_rooms()?;
        let v = floor();
        if std::env::var_os(CHILD).is_none() {
            // The second process gets to the same halfway position without passing through either endpoint.
            stage.draw(&own.scene, &with(&v, &[door(1.)]))?;
            stage.draw(&own.scene, &with(&v, &[door(0.)]))?;
        }
        stage.draw(&own.scene, &with(&v, &[door(0.5)]))?.into_flattened()
    };
    if std::env::var_os(CHILD).is_some() {
        let mut before = Vec::new();
        std::io::stdin().read_to_end(&mut before).unwrap();
        assert!(pixels == before, "different light after restarting");
        return Ok(());
    }
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "probes::blockers::the_same_pose_has_the_same_pixels_in_another_process", "--test-threads=2"])
        .env(CHILD, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(&pixels).unwrap();
    let result = child.wait_with_output().unwrap();
    let log = String::from_utf8_lossy(&result.stdout);
    assert!(result.status.success() && log.contains("1 passed"), "{log}");
    Ok(())
}

#[test]
fn a_probe_under_a_moving_box_returns_to_the_same_place() -> Result<()> {
    let mut stage = Stage::new()?;
    let (own, v) = (two_rooms()?, floor());
    let first = with(&v, &[door(1.)]);
    let image = stage.draw(&own.scene, &first)?;
    let before = stage.report();
    let point = before.probes.iter().find(|p| p.at.x > 1. && p.light.is_some()).unwrap();
    let panel = Blocker {
        place: Pose { origin: point.at.to_array().map(f64::from), ..Pose::default() },
        half: [0.2; 3],
        ..door(0.)
    };
    stage.draw(&own.scene, &with(&v, &[panel]))?;
    let covered = stage.report();
    assert_eq!(covered.inside, before.inside + 1);
    assert!(covered.probes.iter().any(|p| p.at == point.at && p.light.is_none()));
    assert_eq!(stage.draw(&own.scene, &first)?, image);
    assert_eq!(stage.report().inside, before.inside);
    Ok(())
}

#[test]
fn a_covered_grid_with_one_probe_cannot_read_the_next_grids_light() -> Result<()> {
    let mut stage = Stage::new()?;
    let mut own = two_rooms()?;
    own.scene[own.lamp].transform.origin.x = 2.8;
    let mut v = floor();
    v.camera = at(2., 0.8, 0.15).looking_at(Vec3::new(2., 0., 0.), Vec3::UP).into();
    let first = ProbeGrid { center: Vec3::new(2., 1.5, 0.), size: Vec3::new(4., 3., 4.), spacing: 4. };
    let next = ProbeGrid { center: Vec3::new(3., 1.5, 0.5), ..first };
    v.environment.probes = Some(Arc::new(Probes { grids: vec![first, next], ..Default::default() }));
    let cover = |x| Blocker { place: at(x, 1.5, 0.).into(), half: [0.18; 3], ..door(0.) };
    assert!(most(&stage.draw(&own.scene, &with(&v, &[cover(0.4)]))?) > 0);
    let dark = stage.draw(&own.scene, &with(&v, &[cover(2.)]))?;
    let report = stage.report();
    assert!(report.probes[0].light.is_none());
    assert!(report.probes[1].light.unwrap().x > 0.);
    assert_eq!(most(&dark), 0);
    Ok(())
}

#[test]
fn two_views_in_one_submission_keep_their_own_boxes_and_light() -> Result<()> {
    let (own, v) = (two_rooms()?, floor());
    let mut stage = Stage::new()?;
    let open = with(&v, &[door(1.)]);
    let shut = with(&v, &[door(0.)]);
    let a = stage.draw(&own.scene, &open)?;
    let b = stage.draw(&own.scene, &shut)?;
    assert_ne!(mean(&a), mean(&b));
    let Stage { gpu, graph, renderer } = &mut stage;
    // The first view can reuse the submitted light. The second must not overwrite it.
    renderer.record(gpu, graph, &own.scene, &shut)?;
    let before = renderer.output()?;
    renderer.record(gpu, graph, &own.scene, &open)?;
    let after = renderer.output()?;
    graph.submit(gpu)?.wait(gpu)?;
    for (view, expected) in [(before, b), (after, a)] {
        let pixels = gpu.arrived(gpu.bring(view.texture())?)?;
        assert!(pixels.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).eq(expected));
    }
    Ok(())
}

#[test]
fn a_large_live_grid_uses_a_quarter_of_the_rays_and_keeps_all_points() -> Result<()> {
    let mut stage = Stage::new()?;
    let scene = Scene::new();
    let mut v = floor();
    v.environment.probes = around(Vec3::new(1.3, 1.1, 0.7), 0.1);
    v.environment.ambient_energy = 1.;
    let wall = Blocker { place: at(0., 1.5, 0.).into(), half: [0.012, 0.5, 0.35], color: [0.; 3], ..door(0.) };
    let live = with(&v, &[wall]);
    stage.draw(&scene, &live)?;
    let report = stage.report();
    assert_eq!((report.points, report.probes.len(), report.rays), (1001, 1001, 384));
    assert_eq!(report.bounce_rays, 384);
    assert!(report.inside > 0);
    let light = report.probes.iter().filter_map(|p| p.light).collect::<Vec<_>>();
    assert!(light.iter().all(|v| v.is_finite() && v.x > 0.));
    assert!(light.iter().any(|v| v.x < 0.8));
    Ok(())
}

#[test]
fn hidden_boxes_can_be_preloaded_and_an_unprepared_view_names_the_fix() -> Result<()> {
    let (own, v) = (two_rooms()?, floor());
    let live = with(&v, &[door(0.5)]);
    let mut stage = Stage::new()?;
    stage.renderer.load(&stage.gpu, &own.scene, &v)?;
    stage.renderer.finish_loading();
    let before = stage.gpu.pipelines_made();
    let fault = stage.draw(&own.scene, &live).unwrap_err();
    assert!(fault.fix.contains("environment.blockers"), "{fault}");
    assert_eq!(stage.gpu.pipelines_made(), before);

    let mut stage = Stage::new()?;
    let mut registry = Shaders::default();
    registry.load::<Standard>("")?;
    let quality = Quality { size: SIZE, samples: 1, shadow_size: 64, ..Quality::default() };
    let empty = with(&v, &[]);
    let set = Preload { shaders: &registry, quality, scenes: vec![(&own.scene, &empty)] };
    stage.renderer.preload_with(&stage.gpu, &[set])?;
    stage.renderer.finish_loading();
    let before = stage.gpu.pipelines_made();
    let picture = stage.draw(&own.scene, &live)?;
    assert!(mean(&picture) > 0.);
    assert_eq!(stage.gpu.pipelines_made(), before);
    stage.renderer.reload(&stage.gpu, &own.scene, &v)?;
    let after = stage.gpu.pipelines_made();
    assert_eq!(stage.draw(&own.scene, &live)?, picture);
    assert_eq!(stage.gpu.pipelines_made(), after);
    Ok(())
}

// On Metal a fused multiply and subtraction can turn the cross product of parallel
// endpoints into a small nonzero number. Test the segment on the card itself.
#[test]
fn a_lamp_segment_parallel_to_a_box_face_stays_inside_its_slab() -> Result<()> {
    use agentengine_gpu::wgpu::*;
    let gpu = Gpu::headless()?;
    let device = &gpu.device;
    let text = agentengine_gpu::compose("no folder/live_probes.wgsl")?
        + r#"
        @compute @workgroup_size(1)
        fn segment(@builtin(global_invocation_id) id: vec3u) {
            let i = id.x * 6u;
            let a = bitcast<vec3f>(vec3u(found[i], found[i+1u], found[i+2u]));
            let b = bitcast<vec3f>(vec3u(found[i+3u], found[i+4u], found[i+5u]));
            found[i] = u32(crosses_box(a, b, vec3f(1.0)));
        }
    "#;
    let shader = device.create_shader_module(ShaderModuleDescriptor {
        label: Some("lamp segment"),
        source: ShaderSource::Wgsl(text.into()),
    });
    let pass = device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: Some("lamp segment"),
        layout: None,
        module: &shader,
        entry_point: Some("segment"),
        compilation_options: Default::default(),
        cache: None,
    });
    let cases: [([f32; 6], bool); 9] = [
        ([-3., -0.9999, -0.9999, 0., -0.9999, -0.9999], true),
        ([-3., -1.0001, -0.9999, 0., -1.0001, -0.9999], false),
        ([-3., -1., 0., 3., -1., 0.], true),
        ([-3., 0., 0., -2., 0., 0.], false),
        ([-3., 0., 0., -1., 0., 0.], false),
        ([-1., 0., 0., -3., 0., 0.], false),
        ([-1., 0., 0., 3., 0., 0.], true),
        ([-2., 0., 0., 0., 3., 0.], false),
        ([-2., 0., 0., 0., 1., 0.], true),
    ];
    let input = cases.map(|(edge, _)| edge);
    let size = size_of_val(&input) as u64;
    let buffer =
        |usage| device.create_buffer(&BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
    let data = buffer(BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST);
    let result = buffer(BufferUsages::MAP_READ | BufferUsages::COPY_DST);
    gpu.queue.write_buffer(&data, 0, bytemuck::cast_slice(&input));
    let group = device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &pass.get_bind_group_layout(0),
        entries: &[BindGroupEntry { binding: 9, resource: data.as_entire_binding() }],
    });
    let mut graph = Graph::new(&gpu, 0)?;
    {
        let mut check = graph.compute("lamp segments");
        check.set_pipeline(&pass);
        check.set_bind_group(0, &group, &[]);
        check.dispatch_workgroups(cases.len() as u32, 1, 1);
    }
    graph.encoder.copy_buffer_to_buffer(&data, 0, &result, 0, size);
    let bytes = gpu.map_read(&result, graph.submit(&gpu)?.index)?;
    for ((edge, expected), words) in cases.into_iter().zip(bytemuck::cast_slice::<_, [u32; 6]>(&bytes)) {
        assert_eq!(words[0], u32::from(expected), "{edge:?}");
    }
    Ok(())
}

#[test]
fn a_blocker_stays_with_a_door_during_replacement() -> Result<()> {
    agentengine_testkit::at_night!();
    for samples in [1, 4] {
        let mut stage = Stage::with(samples)?;
        let Rooms { mut scene, lamp, .. } = two_rooms()?;
        let mut v = floor();
        v.layers = 1 | 4;
        Arc::make_mut(v.environment.probes.as_mut().unwrap()).layers = 1 | 2;
        v.camera = at(2., 1., 0.).looking_at(Vec3::new(0., 1., 0.), Vec3::UP).into();
        let mut face = library::cuboid(Vec3::from(door(0.).half) * 2.)?.surfaces()[0].clone();
        face.material = Some(Material::new(library::Unshaded { albedo: Color::rgb(1., 0., 0.) }));
        let mesh = Mesh::single(face)?;
        let part = |open: f32| Part {
            mesh: mesh.clone(),
            instance: Instance { transform: at(0., 1., open * 1.04), ..Default::default() },
        };
        let add = |scene: &mut Scene, open| -> Result<_> {
            let id = scene.add(Assembly::new(vec![part(open)])?);
            scene[id].layers = 4;
            scene.set_cell(id, Some(DrawCell { name: "panel".into(), door: true }));
            Ok(id)
        };
        let panel = add(&mut scene, 0.)?;
        v.environment.blocker_panels = Some(Arc::new(HashMap::from([(door(0.).key, panel)])));
        let closed = with(&v, &[door(0.)]);
        let open = with(&v, &[door(1.)]);
        stage.renderer.load_cells(&stage.gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
        assert!(stage.renderer.stream_cells(&stage.gpu, &scene, &[&closed], true)?);
        stage.renderer.load(&stage.gpu, &scene, &closed)?;
        stage.renderer.finish_loading();
        let made = stage.gpu.pipelines_made();
        let center = (SIZE[0] * (SIZE[1] / 2) + SIZE[0] / 2) as usize;
        let mut draw = |scene: &Scene, view: &View, exact: bool| -> Result<_> {
            assert_eq!(stage.renderer.stream_cells(&stage.gpu, scene, &[view], exact)?, exact);
            let image = stage.draw(scene, view)?;
            let report = stage.report();
            assert_eq!(stage.gpu.pipelines_made(), made);
            Ok((image[center], receiving(&report), report.updates, report.blockers))
        };
        let shut = draw(&scene, &closed, true)?;
        assert_eq!(shut.0, [255, 0, 0]);
        assert_eq!(shut.3, 1);
        assert!(shut.1.iter().all(|x| *x == 0.));
        let Content::Assembly(parts) = &mut scene[panel].content else { unreachable!() };
        parts.set(0, Some(part(1.)))?;
        for _ in 0..3 {
            assert_eq!(draw(&scene, &open, false)?, shut);
        }
        let bright = draw(&scene, &open, true)?;
        assert_ne!(bright.0, shut.0);
        assert!(bright.1.iter().sum::<f32>() > 1.);
        assert_eq!(bright.2, shut.2 + 1);

        // Close again. Only the panel is waiting. A separate box and a lamp
        // still affect the very picture in which they change.
        let Content::Assembly(parts) = &mut scene[panel].content else { unreachable!() };
        parts.set(0, Some(part(0.)))?;
        let other = |turn| Blocker { key: 18, ..door(turn) };
        let dark = draw(&scene, &with(&v, &[door(0.), other(0.)]), false)?;
        assert_eq!((dark.0, dark.1, dark.3), (bright.0, shut.1.clone(), 2));
        let clear = draw(&scene, &with(&v, &[door(0.), other(1.)]), false)?;
        assert!(clear.1.iter().sum::<f32>() > 1.);
        let energy = light_of(&mut scene, lamp).energy;
        light_of(&mut scene, lamp).energy = 0.;
        assert_eq!(draw(&scene, &closed, false)?.1, shut.1);
        light_of(&mut scene, lamp).energy = energy;
        assert_eq!(draw(&scene, &closed, false)?.1, bright.1);
        assert_eq!(draw(&scene, &closed, true)?.1, shut.1);

        // Remove the panel and its box together. A new panel in the same
        // cell must not darken the room before that cell is drawn.
        assert!(scene.remove(panel));
        let mut empty = with(&v, &[]);
        empty.environment.blocker_panels = None;
        let gone = draw(&scene, &empty, true)?;
        assert_eq!(gone.3, 0);
        assert_ne!(gone.0, shut.0);
        assert!(gone.1.iter().sum::<f32>() > 1.);
        let next = add(&mut scene, 0.)?;
        let mut arrive = closed.clone();
        arrive.environment.blocker_panels = Some(Arc::new(HashMap::from([(door(0.).key, next)])));
        let waiting = draw(&scene, &arrive, false)?;
        assert_eq!((waiting.0, waiting.1, waiting.3), (gone.0, gone.1.clone(), 0));
        let back = draw(&scene, &arrive, true)?;
        assert_eq!((back.0, &back.1, back.3), (shut.0, &shut.1, 1));

        // Replace the panel with an unmarked one. Its old box leaves only
        // when the new list takes over, even though the key has gone.
        assert!(scene.remove(next));
        let blank = add(&mut scene, 1.)?;
        empty.environment.blockers = None;
        assert_eq!(draw(&scene, &empty, false)?, back);
        let mut unbound = open.clone();
        unbound.environment.blocker_panels = None;
        let freed = draw(&scene, &unbound, false)?;
        assert_eq!((freed.0, freed.1, freed.3), (shut.0, bright.1, 1));
        assert_eq!(draw(&scene, &empty, false)?.1, shut.1);
        let replaced = draw(&scene, &empty, true)?;
        assert_eq!((replaced.0, &replaced.1, replaced.3), (bright.0, &gone.1, 0));
        assert!(scene.remove(blank));
        let again = add(&mut scene, 0.)?;
        arrive.environment.blocker_panels = Some(Arc::new(HashMap::from([(door(0.).key, again)])));
        assert_eq!(draw(&scene, &arrive, false)?, replaced);
        assert_eq!(draw(&scene, &arrive, true)?.1, shut.1);
    }
    Ok(())
}

#[test]
fn a_blocker_leaves_with_a_hidden_panel_though_the_rest_of_the_cell_is_drawn() -> Result<()> {
    let mut stage = Stage::new()?;
    let Rooms { mut scene, .. } = two_rooms()?;
    let mut v = floor();
    v.layers = 1 | 4;
    Arc::make_mut(v.environment.probes.as_mut().unwrap()).layers = 1 | 2;
    let mut add = |place| -> Result<_> {
        let id = scene.add(Node::from(library::cuboid(Vec3::from(door(0.).half) * 2.)?).at(place));
        scene[id].layers = 4;
        scene.set_cell(id, Some(DrawCell { name: "hall".into(), door: false }));
        Ok(id)
    };
    let (panel, _) = (add(at(0., 1., 0.))?, add(at(-2., 1., 0.))?);
    v = with(&v, &[door(0.)]);
    v.environment.blocker_panels = Some(Arc::new(HashMap::from([(door(0.).key, panel)])));
    stage.renderer.load_cells(&stage.gpu, StreamBudget::default())?;
    for (visible, blockers) in [(true, 1), (false, 0), (true, 1)] {
        scene[panel].visible = visible;
        assert!(stage.renderer.stream_cells(&stage.gpu, &scene, &[&v], true)?);
        stage.draw(&scene, &v)?;
        assert_eq!(stage.report().blockers, blockers);
    }
    Ok(())
}
