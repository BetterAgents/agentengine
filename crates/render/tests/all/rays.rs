//! The ordinary path always runs. Only the tests asking a real ray query need hardware.
mod order;
mod query;

use agentengine_core::{Color, Result, Transform3D, Vec2, Vec3, Vec4};
use agentengine_gpu::{Gpu, Graph};
use agentengine_render::{library::Standard, *};
use query::{Queries, Ray};

fn device() -> Result<Option<Gpu>> {
    let gpu = Gpu::with_rays()?;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let info = gpu.adapter.get_info();
        let query = agentengine_gpu::wgpu::Features::EXPERIMENTAL_RAY_QUERY;
        let limits = gpu.device.limits();
        eprintln!(
            "{} ({:?}) EXPERIMENTAL_RAY_QUERY offered={} requested={} TLAS instances={} BLAS primitives={}",
            info.name,
            info.backend,
            gpu.adapter.features().contains(query),
            gpu.device.features().contains(query),
            limits.max_tlas_instance_count,
            limits.max_blas_primitive_count,
        );
    });
    if let Err(reason) = gpu.can_trace() {
        eprintln!("Skipping hardware ray queries: {reason}");
        assert!(!reason.fix.is_empty());
        return Ok(None);
    }
    Ok(Some(gpu))
}

fn assembly_device() -> Result<Option<Gpu>> {
    let Some(gpu) = device()? else { return Ok(None) };
    if !gpu.features.contains(agentengine_gpu::wgpu::Features::INDIRECT_FIRST_INSTANCE) {
        eprintln!("Skipping assemblies without INDIRECT_FIRST_INSTANCE");
        return Ok(None);
    }
    Ok(Some(gpu))
}

fn renderer(gpu: &Gpu, samples: u32) -> Result<Renderer> {
    let quality = Quality { size: [96, 64], samples, shadow_size: 32, ..Default::default() };
    Renderer::new(gpu, "no folder", quality)
}

fn view() -> View {
    let mut view = View::default();
    view.environment.rays = Some(Rays::default());
    view
}

fn at(x: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, 0., z), ..Transform3D::IDENTITY }
}

fn forward(x: f32, far: f32) -> Ray {
    Ray::new([x, 0.12, 0.], [0., 0., -1.], far)
}

fn panel() -> Surface {
    Surface {
        positions: vec![Vec3::new(-1., -1., 0.), Vec3::new(1., -1., 0.), Vec3::new(1., 1., 0.), Vec3::new(-1., 1., 0.)],
        normals: vec![Vec3::new(0., 0., 1.); 4],
        uv: vec![Vec2::ZERO, Vec2::new(1., 0.), Vec2::new(1., 1.), Vec2::new(0., 1.)],
        indices: vec![0, 2, 1, 0, 3, 2],
        ..Default::default()
    }
}

fn paint() -> Material {
    Material::new(Standard {
        albedo: Color::rgb(1., 0., 0.5),
        metallic: 0.25,
        roughness: 0.75,
        emission: Color::rgb(0., 1., 0.),
        emission_energy: 2.,
        ..Default::default()
    })
}

fn picture(renderer: &mut Renderer, gpu: &Gpu, graph: &mut Graph, scene: &Scene, view: &View) -> Result<Vec<u8>> {
    renderer.draw(gpu, graph, scene, view)?.0.wait(gpu)?;
    renderer.read_back(gpu)
}

#[test]
fn an_ordinary_device_keeps_its_picture_and_explains_a_late_request() -> Result<()> {
    agentengine_gpu::compose("ray_scene.wgsl")?;
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    scene.add(Node::from(Mesh::single(panel())?).material(paint()).at(at(0., -2.)));
    for samples in [1, 4] {
        let mut r = renderer(&gpu, samples)?;
        r.load(&gpu, &scene, &View::default())?;
        let pipelines = gpu.pipelines_made();
        let count = r.pipeline_count();
        r.prepare_rays(&gpu);
        assert!(r.ray_layout().is_none());
        r.finish_loading();
        let plain = picture(&mut r, &gpu, &mut graph, &scene, &View::default())?;
        assert!(r.ray_report().is_none());
        r.set_ray_overlay(true);
        let fallback = picture(&mut r, &gpu, &mut graph, &scene, &view())?;
        let report = r.ray_report().unwrap();
        assert_eq!(report.fault.as_ref(), Some(&gpu.can_trace().unwrap_err()));
        assert_eq!((report.built, report.queries), (0, 0));
        assert!(r.ray_group().is_none());
        assert_eq!(plain, fallback);
        let absent = picture(&mut r, &gpu, &mut graph, &scene, &View::default())?;
        assert!(r.ray_report().unwrap().fault.as_ref().unwrap().fix.contains("sky"));
        assert_eq!(plain, absent);
        assert_eq!((gpu.pipelines_made(), r.pipeline_count()), (pipelines, count));
    }
    Ok(())
}

#[test]
fn even_a_capable_device_needs_to_load_the_shader_before_play() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = renderer(&gpu, 1)?;
    let scene = Scene::new();
    r.load(&gpu, &scene, &View::default())?;
    r.finish_loading();
    let pipelines = gpu.pipelines_made();
    r.prepare_rays(&gpu);
    let plain = picture(&mut r, &gpu, &mut graph, &scene, &View::default())?;
    r.set_ray_overlay(true);
    assert_eq!(plain, picture(&mut r, &gpu, &mut graph, &scene, &view())?);
    let fault = r.ray_report().unwrap().fault.as_ref().unwrap();
    assert!(fault.fix.contains("finish_loading"));
    assert!(r.ray_group().is_none());
    assert_eq!(gpu.pipelines_made(), pipelines);
    Ok(())
}

struct Stage<'a> {
    gpu: &'a Gpu,
    graph: Graph,
    r: Renderer,
    queries: Queries,
    pipelines: usize,
}

impl<'a> Stage<'a> {
    fn new(gpu: &'a Gpu, samples: u32, scene: &Scene, view: &View) -> Result<Self> {
        let mut r = renderer(gpu, samples)?;
        if scene.has_cells() {
            r.load_cells(gpu, StreamBudget::default())?;
            r.stream_cells(gpu, scene, &[view], true)?;
        }
        r.load(gpu, scene, view)?;
        let queries = Queries::new(gpu, &r)?;
        r.finish_loading();
        Ok(Self { gpu, graph: Graph::new(gpu, 0)?, r, queries, pipelines: gpu.pipelines_made() })
    }

    fn ask(&mut self, scene: &Scene, view: &View, rays: &[Ray]) -> Result<Vec<Ray>> {
        if scene.has_cells() {
            self.r.stream_cells(self.gpu, scene, &[view], true)?;
        }
        self.r.record(self.gpu, &mut self.graph, scene, view)?;
        let read = self.queries.record(self.gpu, &mut self.graph, &self.r, rays)?;
        let frame = self.graph.submit(self.gpu)?;
        let result = query::read(self.gpu, &read, frame.index)?;
        assert_eq!(self.gpu.pipelines_made(), self.pipelines);
        Ok(result)
    }

    fn report(&self) -> &RayReport {
        self.r.ray_report().unwrap()
    }
}

#[cfg(feature = "models")]
#[test]
fn both_astc_block_sizes_keep_cutout_holes_and_ignore_the_next_mip() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let view = view();
    for format in [Format::Astc4, Format::Astc6] {
        let side = format.block();
        // Two constant blocks with opposite alpha, then one blue block in the next level.
        let mut bytes = vec![];
        for rgba in [[255, 0, 0, 0], [0, 255, 0, 255], [0, 0, 255, 255]] {
            bytes.extend([0xfc, 0xfd, 255, 255, 255, 255, 255, 255]);
            bytes.extend(rgba.into_iter().flat_map(|v| [v, v]));
        }
        let pixels = Pixels { size: [2 * side, side, 1], kind: TextureKind::D2, format, bytes };
        let cut = Material::new(models::CutLook {
            alpha_cut: 0.5,
            albedo_texture: Texture::mipmapped(pixels, 2)?,
            ..Default::default()
        });
        let mut scene = Scene::new();
        scene.add(Node::from(Mesh::single(panel())?).material(cut).at(at(0., -2.)));
        let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
        let hits = stage.ask(&scene, &view, &[forward(-0.5, 4.), forward(0.5, 4.)])?;
        hits[0].check(4., false);
        hits[1].check(2., true);
        let [r, g, b, _] = hits[1].color_metal;
        assert!((r - 0.21404).abs() < 0.0001 && r == g && b == 0., "{format:?}: {hits:?}");
        assert_eq!(stage.report().reduced, 0);
    }
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn a_fence_cuts_both_kinds_of_ray_and_a_departed_cell_leaves_no_hit() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let view = view();
    for samples in [1, 4] {
        let mut scene = Scene::new();
        let mesh = Mesh::single(panel())?;
        let wall = scene.add(Node::from(mesh.clone()).material(paint()).at(at(0., -5.)));
        scene.set_cell(wall, Some(DrawCell { name: "hall".into(), door: true }));
        let cut = Material::new(models::CutLook {
            alpha_cut: 0.5,
            albedo_texture: Texture::rgba8(2, 1, vec![0, 255, 0, 0, 0, 255, 0, 255])?,
            ..Default::default()
        });
        let fence = scene.add(Node::from(mesh).material(cut.clone()).at(at(0., -2.)));
        scene.set_cell(fence, Some(DrawCell { name: "fence".into(), door: false }));
        let mut stage = Stage::new(&gpu, samples, &scene, &view)?;
        stage.r.set_ray_overlay(true);
        let rays = [forward(-0.5, 10.), forward(0.5, 10.), forward(-0.5, 3.), forward(0.5, 3.)];
        let first = stage.ask(&scene, &view, &rays)?;
        first[0].check(5., true);
        first[1].check(2., true);
        first[2].check(3., false);
        first[3].check(2., true);
        assert_eq!(first[1].color_metal[..3], [0., 1., 0.]);
        assert_eq!(first[0].glow_rough, [0., 2., 0., 0.75]);
        assert_eq!(first[0].color_metal[3], 0.25);
        assert!((first[0].color_metal[2] - 0.21404).abs() < 0.0001);
        let report = stage.report().clone();
        assert_eq!((report.instances, report.meshes, report.built, report.triangles), (2, 1, 0, 2));
        assert_eq!(report.queries, 96 * 64);
        let image = stage.r.read_back(&gpu)?;
        let repeat = stage.ask(&scene, &view, &rays)?;
        assert_eq!(bytemuck::cast_slice::<_, u8>(&first), bytemuck::cast_slice::<_, u8>(&repeat));
        assert_eq!(image, stage.r.read_back(&gpu)?);
        assert_eq!(report.revision, stage.report().revision);
        scene[wall].transform = at(0., -7.);
        stage.ask(&scene, &view, &rays)?[0].check(7., true);
        assert_ne!(report.revision, stage.report().revision);
        assert_eq!(stage.report().compacted, 1);
        cut.edit::<models::CutLook>(|m| m.uv_x.z = 0.5)?;
        let reversed = stage.ask(&scene, &view, &rays)?;
        reversed[0].check(2., true);
        reversed[1].check(7., true);
        assert!(scene.remove(wall));
        let remaining = stage.ask(&scene, &view, &rays)?;
        remaining[0].check(2., true);
        remaining[1].check(10., false);
        assert_eq!(stage.report().instances, 1);
    }
    Ok(())
}

#[test]
fn copies_behind_the_eye_surface_overrides_and_shadow_masks_remain_independent() -> Result<()> {
    let Some(gpu) = assembly_device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let mut other = panel();
    for p in &mut other.positions {
        p.x += 3.;
    }
    let mut front = panel();
    front.material = Some(paint());
    let mesh = Mesh::new(vec![front, other])?;
    let copy = |x, z| Instance { transform: at(x, z), ..Default::default() };
    let mut copies = Node::from(MultiMesh::new(mesh.clone(), vec![copy(0., -2.), copy(0., 4.)]));
    let blue = Material::new(Standard { albedo: Color::rgb(0., 0., 1.), ..Default::default() });
    copies.surface_overrides = vec![None, Some(blue)];
    copies.shadow = Shadow::Off;
    scene.add(copies);
    let item = |x| Part { mesh: mesh.clone(), instance: copy(x, 0.) };
    let mut parts = Node::from(Assembly::new(vec![item(-4.), item(-8.)])?).at(at(1., -3.)).material(paint());
    parts.shadow = Shadow::Only;
    let id = scene.add(parts);
    let mut view = view();
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    let rays = [
        forward(0., 10.),
        forward(3., 10.),
        Ray::new([0., 0., 0.], [0., 0., 1.], 10.),
        // Avoid the edge at x = -3 of the second copy's other surface.
        forward(-2.75, 10.),
        forward(-7., 10.),
    ];
    let hits = stage.ask(&scene, &view, &rays)?;
    hits[0].check(2., true); // second surface of the shadow-only copy behind the panel
    hits[1].check(2., false);
    hits[2].check(4., false);
    hits[3].check(10., true);
    hits[4].check(10., true);
    assert_eq!(hits[1].color_metal[..3], [0., 0., 1.]);
    assert!(hits[2].normal_distance[2] < -0.999);
    assert!(!hits[0].back() && hits[2].back());
    assert_eq!((stage.report().instances, stage.report().meshes), (4, 1));
    let revision = stage.report().revision;
    view.camera = at(0., 1.).into();
    assert_eq!(hits, stage.ask(&scene, &view, &rays)?);
    assert_eq!(revision, stage.report().revision);
    let Content::Assembly(parts) = &mut scene[id].content else { unreachable!() };
    parts.set(0, None)?;
    let hits = stage.ask(&scene, &view, &rays)?;
    hits[0].check(2., false);
    hits[3].check(10., false);
    hits[4].check(10., true);
    assert_eq!(stage.report().instances, 3);
    Ok(())
}

#[test]
fn two_views_can_share_a_build_and_abandoning_one_never_publishes_it() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let view = view();
    let id = scene.add(Node::from(Mesh::single(panel())?).material(paint()).at(at(0., -2.)));
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    let rays = [forward(0., 10.)];
    // A second scene has a fresh allocation but the same loaded pipelines.
    let mut another = Scene::new();
    let next = another.add(Node::from(Mesh::single(panel())?).material(paint()).at(at(0., -3.)));
    let Stage { graph, r, queries, .. } = &mut stage;
    r.record(&gpu, graph, &another, &view)?;
    assert_eq!(r.ray_report().unwrap().built, 1);
    graph.begin(&gpu);
    r.record(&gpu, graph, &another, &view)?;
    assert_eq!(r.ray_report().unwrap().built, 1);
    let a = queries.record(&gpu, graph, r, &rays)?;
    another[next].transform = at(0., -6.);
    r.record(&gpu, graph, &another, &view)?;
    assert_eq!(r.ray_report().unwrap().built, 0);
    let b = queries.record(&gpu, graph, r, &rays)?;
    let frame = graph.submit(&gpu)?;
    query::read(&gpu, &a, frame.index.clone())?[0].check(3., true);
    query::read(&gpu, &b, frame.index)?[0].check(6., true);
    stage.ask(&scene, &view, &rays)?[0].check(2., true);
    scene.remove(id);
    stage.ask(&scene, &view, &rays)?[0].check(10., false);
    assert_eq!((stage.report().meshes, stage.report().instances), (0, 0));
    Ok(())
}

#[test]
fn an_unavailable_pose_never_leaves_a_solid_rest_shape_in_the_ray_scene() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let mesh = Mesh::single(panel())?;
    let figure = Skin::new(mesh.clone(), vec![Bends::default()], 1)?.figure();
    let wall = scene.add(Node::from(mesh).at(at(0., -6.)).material(paint()));
    scene.add(Node::from(figure.mesh()).at(at(0., -2.)).material(paint()));
    let view = view();
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    // The same source mesh is both a rigid wall and a figure. Never trace
    // the figure's rest shape when its bent positions are unavailable.
    for x in [0., 3., 0.] {
        figure.pose(&[at(x, 0.)], &[])?;
        let hits = stage.ask(&scene, &view, &[forward(0., 8.), forward(3., 8.)])?;
        hits[0].check(6., true);
        hits[1].check(8., false);
        let report = stage.report();
        assert_eq!((report.figures, report.instances, report.meshes), (1, 1, 1));
    }
    scene.remove(wall);
    stage.ask(&scene, &view, &[forward(0., 8.)])?[0].check(8., false);
    assert_eq!((stage.report().figures, stage.report().instances), (1, 0));
    Ok(())
}

#[test]
fn a_probe_layer_and_the_eye_keep_distinct_groups_until_submission() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let mesh = Mesh::single(panel())?;
    scene.add(Node::from(mesh.clone()).material(paint()).at(at(0., -2.)));
    let blue = Material::new(Standard { albedo: Color::rgb(0., 0., 1.), ..Default::default() });
    let mut proxy = Node::from(mesh).material(blue).at(at(0., -5.));
    proxy.layers = 2;
    scene.add(proxy);
    let player = View { layers: 1, ..view() };
    let probes = View { layers: 2, ..view() };
    let Stage { mut graph, mut r, queries, pipelines, .. } = Stage::new(&gpu, 1, &scene, &player)?;
    r.set_ray_overlay(true);
    r.record(&gpu, &mut graph, &scene, &player)?;
    let eye = r.ray_group().unwrap().clone();
    assert_eq!(r.ray_report().unwrap().queries, 96 * 64);
    r.set_ray_overlay(false);
    r.record(&gpu, &mut graph, &scene, &probes)?;
    let report = r.ray_report().unwrap();
    assert_eq!((report.instances, report.built, report.queries), (1, 0, 0));
    // Query both groups after recording the second. Neither build has been submitted.
    let rays = [forward(0., 10.)];
    let a = queries.group(&gpu, &mut graph, &eye, &rays)?;
    let b = queries.record(&gpu, &mut graph, &r, &rays)?;
    let frame = graph.submit(&gpu)?;
    let first = query::read(&gpu, &a, frame.index.clone())?[0];
    let second = query::read(&gpu, &b, frame.index)?[0];
    first.check(2., true);
    second.check(5., true);
    assert_eq!(first.glow_rough[1], 2.);
    assert_eq!(second.color_metal[..3], [0., 0., 1.]);
    assert_eq!(gpu.pipelines_made(), pipelines);
    Ok(())
}

#[test]
fn a_new_mesh_is_visible_to_the_first_query_in_its_recording() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let view = view();
    let id = scene.add(Node::from(Mesh::single(panel())?).material(paint()).at(at(0., -2.)));
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    for i in 0..12 {
        let mut new = panel();
        let depth = 0.125 * (i + 1) as f32;
        for p in &mut new.positions {
            p.z -= depth;
        }
        scene[id].content = Content::Mesh(Mesh::single(new)?);
        let hits = stage.ask(&scene, &view, &[forward(0., 10.)])?;
        assert_eq!(stage.report().built, 1);
        hits[0].check(2. + depth, true);
    }
    Ok(())
}

#[test]
fn inverse_transpose_normals_and_floating_origin_agree_with_the_hit() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let mut face = panel();
    face.normals.fill(Vec3::new(1., 0., 1.).normalized());
    let mut place = at(65_536., -4.);
    place.basis = agentengine_core::Basis::from_scale(Vec3::new(2., 1., 0.5));
    scene.add(Node::from(Mesh::single(face)?).material(paint()).at(place));
    let mut view = view();
    view.camera.origin[0] = 65_536.;
    view.projection = Projection::Orthographic { height: 4. };
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    stage.r.set_ray_overlay(true);
    let hits = stage.ask(&scene, &view, &[forward(0., 8.)])?;
    hits[0].check(4., true);
    let [x, _, z, _] = hits[0].normal_distance;
    assert!((x - 0.24254).abs() < 0.001 && (z - 0.97014).abs() < 0.001, "{hits:?}");
    let image = stage.r.read_back(&gpu)?;
    view.shift = [256., 0., 0.];
    stage.ask(&scene, &view, &[forward(-256., 8.)])?[0].check(4., true);
    assert_eq!(image, stage.r.read_back(&gpu)?);
    Ok(())
}

#[test]
fn every_probe_direction_sees_the_back_of_the_box_and_the_right_face_depth() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let size = Vec3::new(4.6, 5.4, 6.2);
    scene.add(Node::from(library::cuboid(size)?).material(paint()));
    let view = view();
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    // The same six 16 x 16 faces, including their repeated edge texels, as probes.wgsl.
    // Keep the eye off the diagonals so every direction has one closest wall.
    let eye = [0.025, -0.163, 0.406];
    let mut rays = Vec::new();
    let mut expected = Vec::new();
    for face in 0..6 {
        for j in 0..16 {
            for i in 0..16 {
                let [x, y] = [i, j].map(|k| k as f32 / 15. * 2. - 1.);
                let to = match face {
                    0 => [1., -y, x],
                    1 => [-1., -y, -x],
                    2 => [x, 1., -y],
                    3 => [x, -1., y],
                    4 => [-x, -y, 1.],
                    _ => [x, -y, -1.],
                };
                let length = to.iter().map(|v| v * v).sum::<f32>().sqrt();
                rays.push(Ray::new(eye, to.map(|v| v / length), 30.));
                let (axis, distance) = size
                    .to_array()
                    .into_iter()
                    .enumerate()
                    .map(|(k, side)| (k, (side.copysign(to[k]) * 0.5 - eye[k]) / to[k]))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .unwrap();
                expected.push((axis, to[axis].signum(), distance, length));
            }
        }
    }
    let results = stage.ask(&scene, &view, &rays)?;
    for (hit, (axis, sign, distance, length)) in results.iter().zip(expected) {
        hit.check(distance * length, true);
        assert!(hit.back() && hit.normal_distance[axis] * sign < -0.999, "{hit:?}");
        let depth = -hit.normal_distance[3] / length;
        assert!((depth + distance).abs() < 0.0001);
    }
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn a_live_cutout_falls_back_in_the_same_picture_and_the_scene_can_recover() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let image = Texture::rgba8(1, 1, vec![255; 4])?;
    let cut = Material::new(models::CutLook { albedo_texture: image.clone(), alpha_cut: 0.5, ..Default::default() });
    scene.add(Node::from(Mesh::single(panel())?).at(at(0., -2.)).material(cut.clone()));
    let view = view();
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    let rays = [forward(0., 5.)];
    stage.ask(&scene, &view, &rays)?[0].check(2., true);
    let target = Texture::target(2, 2)?;
    cut.edit::<models::CutLook>(|m| m.albedo_texture = target)?;
    stage.r.set_ray_overlay(true);
    let fallback = picture(&mut stage.r, &gpu, &mut stage.graph, &scene, &view)?;
    let reason = stage.report().fault.as_ref().unwrap();
    assert!(reason.cause.contains("render target") && !reason.fix.is_empty(), "{reason}");
    assert!(stage.r.ray_group().is_none());
    stage.r.set_ray_overlay(false);
    let plain = picture(&mut stage.r, &gpu, &mut stage.graph, &scene, &View::default())?;
    assert_eq!(plain, fallback);
    cut.edit::<models::CutLook>(|m| m.albedo_texture = image)?;
    stage.ask(&scene, &view, &rays)?[0].check(2., true);
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn a_cutout_of_a_page_is_solid_to_rays_and_takes_them_from_nobody() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let page = Texture::page(2, 2)?;
    assert!(View::to(&page).is_err(), "no view draws on a page");
    let cut = Material::new(models::CutLook { albedo_texture: page, alpha_cut: 0.5, ..Default::default() });
    scene.add(Node::from(Mesh::single(panel())?).at(at(0., -2.)).material(cut));
    let view = view();
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    stage.ask(&scene, &view, &[forward(0., 5.)])?[0].check(2., true);
    assert!(stage.report().fault.is_none());
    Ok(())
}

#[test]
fn the_nearest_limit_follows_the_eye_even_if_all_copies_are_behind_it() -> Result<()> {
    let Some(gpu) = device()? else { return Ok(()) };
    let limit = (gpu.device.limits().max_tlas_instance_count as usize).min(20_000);
    let item = |x, z| Instance { transform: at(x, z), ..Default::default() };
    let mut copies = vec![item(4000., 2.)];
    copies.extend((1..limit).map(|i| item(100. + (i % 200) as f32 * 3., 4. + (i / 200) as f32 * 2.)));
    copies.push(item(0., 2.));
    let mut scene = Scene::new();
    scene.add(Node::from(MultiMesh::new(Mesh::single(panel())?, copies)).material(paint()));
    let mut view = view();
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    let rays = [0., 4000.].map(|x| Ray::new([x, 0.3, 0.], [0., 0., 1.], 3.));
    let hits = stage.ask(&scene, &view, &rays)?;
    assert_eq!((stage.report().instances, stage.report().omitted), (limit, 1));
    hits[0].check(2., true);
    hits[1].check(3., false);
    view.camera.origin[0] = 4000.;
    let hits = stage.ask(&scene, &view, &rays)?;
    hits[0].check(3., false);
    hits[1].check(2., true);
    assert_eq!((stage.report().meshes, stage.report().built), (1, 0));
    Ok(())
}

#[test]
fn rays_follow_the_visible_assembly_until_its_replacement_arrives() -> Result<()> {
    let Some(gpu) = assembly_device()? else { return Ok(()) };
    let view = View { projection: Projection::Orthographic { height: 3.2 }, ..view() };
    let mesh = library::cuboid(Vec3::new(0.9, 1., 0.2))?;
    let part = |x, color| Part {
        mesh: mesh.clone(),
        instance: Instance { transform: at(x, -3.), color, ..Default::default() },
    };
    let red = Color::rgb(1., 0., 0.);
    let blue = Color::rgb(0., 0., 1.);
    let rays = [-1.5, -0.25, 0.67, 1.5].map(|x| forward(x, 6.));
    for samples in [1, 4] {
        let mut scene = Scene::new();
        let parts = Assembly::new(vec![part(-1.5, blue), part(0.1, red), part(1.5, red)])?;
        let paint = Material::new(Standard { vertex_color: true, ..Default::default() });
        let cell = Some(DrawCell { name: "panels".into(), door: false });
        let id = scene.add(Node::from(parts).material(paint.clone()));
        scene.set_cell(id, cell.clone());
        let mut r = renderer(&gpu, samples)?;
        r.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
        assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
        r.load(&gpu, &scene, &view)?;
        let queries = Queries::new(&gpu, &r)?;
        r.finish_loading();
        let pipelines = gpu.pipelines_made();
        let mut graph = Graph::new(&gpu, 0)?;
        let draw = |r: &mut Renderer, graph: &mut Graph, scene: &Scene| -> Result<_> {
            r.record(&gpu, graph, scene, &view)?;
            assert_eq!(r.recorded_samples()?, samples);
            let read = queries.record(&gpu, graph, r, &rays)?;
            let hits = query::read(&gpu, &read, graph.submit(&gpu)?.index)?;
            let report = r.ray_report().unwrap();
            Ok((r.read_back(&gpu)?, hits, report.revision))
        };
        let (before, old, revision) = draw(&mut r, &mut graph, &scene)?;
        // One slot leaves, another moves five pixels and a third changes only its tint.
        let Content::Assembly(parts) = &mut scene[id].content else { unreachable!() };
        parts.set(0, None)?;
        parts.set(1, Some(part(0.35, red)))?;
        parts.set(2, Some(part(1.5, blue)))?;
        assert!(!r.stream_cells(&gpu, &scene, &[&view], false)?);
        assert!(r.streamed().unwrap().all.uploaded <= 16);
        let (pending, held, waiting) = draw(&mut r, &mut graph, &scene)?;
        assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
        let (after, new, adopted) = draw(&mut r, &mut graph, &scene)?;
        assert!(before == pending && pending != after);
        old[0].check(2.9, true);
        old[1].check(2.9, true);
        old[2].check(6., false);
        assert_eq!(old[3].color_metal[..3], [1., 0., 0.]);
        new[0].check(6., false);
        new[1].check(6., false);
        new[2].check(2.9, true);
        assert_eq!(new[3].color_metal[..3], [0., 0., 1.]);
        assert_eq!(held, old);
        assert_eq!(waiting, revision);
        assert_ne!(adopted, waiting);

        // A skipped ray build drops the previous ray scene. The retained
        // raster bank must still work even if its node no longer exists.
        r.skip = Some("rays".into());
        picture(&mut r, &gpu, &mut graph, &scene, &view)?;
        assert!(r.ray_report().is_none());
        r.skip = None;
        assert!(scene.remove(id));
        let mut next = part(-1.5, red);
        next.mesh = library::cuboid(Vec3::new(0.75, 1., 0.4))?;
        let entering = scene.add(Node::from(Assembly::new(vec![next])?).material(paint));
        scene.set_cell(entering, cell);
        assert!(!r.stream_cells(&gpu, &scene, &[&view], false)?);
        let (pending, held, _) = draw(&mut r, &mut graph, &scene)?;
        assert!(pending == after);
        assert_eq!(held, new);
        assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
        let (arrived, hits, _) = draw(&mut r, &mut graph, &scene)?;
        assert!(arrived != pending);
        hits[0].check(2.8, true);
        hits[2].check(6., false);
        hits[3].check(6., false);
        assert_eq!(gpu.pipelines_made(), pipelines);
    }
    Ok(())
}

#[test]
fn editable_assembly_rays_follow_paint_pose_and_replacement() -> Result<()> {
    let Some(gpu) = assembly_device()? else { return Ok(()) };
    let mut scene = Scene::new();
    let view = view();
    let paint = Material::new(Standard { vertex_color: true, ..Default::default() });
    let mut part =
        Part { mesh: Mesh::single(panel())?, instance: Instance { transform: at(0., -2.), ..Default::default() } };
    let id = scene.add(Node::from(Assembly::new(vec![part.clone()])?).material(paint));
    let mut stage = Stage::new(&gpu, 1, &scene, &view)?;
    let rays = [forward(0., 8.)];
    let initial = stage.ask(&scene, &view, &rays)?[0];
    initial.check(2., true);
    assert_eq!(initial.color_metal[..3], [1.; 3]);
    part.instance.color = Color::rgb(0., 1., 0.);
    let Content::Assembly(parts) = &mut scene[id].content else { unreachable!() };
    parts.set(0, Some(part.clone()))?;
    let green = stage.ask(&scene, &view, &rays)?[0];
    green.check(2., true);
    assert_eq!(green.color_metal[..3], [0., 1., 0.]);
    part.instance.transform = at(0., -4.);
    let Content::Assembly(parts) = &mut scene[id].content else { unreachable!() };
    parts.set(0, Some(part.clone()))?;
    stage.ask(&scene, &view, &rays)?[0].check(4., true);
    part.instance.transform = at(0., -6.);
    scene[id].content = Content::Assembly(Assembly::new(vec![part])?);
    stage.ask(&scene, &view, &rays)?[0].check(6., true);
    Ok(())
}

/// Rays do not run the shader of what they hit, and a function has no other form. The author gives its material a color
/// and an emission that fit.
#[test]
fn a_ray_sees_the_plain_color_of_a_surface_function() -> Result<()> {
    params! {struct Own("function") {
        unshaded: bool = false, normal_scale: f32 = 0., alone: bool = true, tint: Color = Color::new(1., 0., 0.5, 0.25),
        surface: Vec4 = Vec4::new(0.25, 0.75, 0.5, 1.), numbers: Vec4 = Vec4::ZERO, albedo_texture: Texture = white,
        normal_texture: Texture = white, metal_texture: Texture = white,
    }}
    let Some(gpu) = device()? else { return Ok(()) };
    let mut graph = Graph::new(&gpu, 0)?;
    let mut r = renderer(&gpu, 1)?;
    let text =
        "fn surface(at: Point) -> Look { var look = plain(at); look.color = vec3f(0.0, 1.0, 0.0); return look; }";
    r.set_functions(vec![Function::read("green", "shaders/green.wgsl", text, &|_| Ok(()))?])?;
    let mut scene = Scene::new();
    scene.add(
        Node::from(Mesh::single(panel())?).material(Material::with_function("green", Own::default())).at(at(0., -2.)),
    );
    r.load(&gpu, &scene, &view())?;
    let queries = Queries::new(&gpu, &r)?;
    r.record(&gpu, &mut graph, &scene, &view())?;
    let asked = queries.record(&gpu, &mut graph, &r, &[forward(0., 9.)])?;
    let frame = graph.submit(&gpu)?;
    let hits = query::read(&gpu, &asked, frame.index)?;
    assert!(hits[0].color_metal.iter().zip([1., 0., 0.21, 0.25]).all(|(a, b)| (a - b).abs() < 0.02), "{hits:?}");
    assert!(hits[0].glow_rough.iter().zip([0.5, 1., 0.25, 0.75]).all(|(a, b)| (a - b).abs() < 0.02), "{hits:?}");
    Ok(())
}
