//! Compare a walk with a fresh set of lists after every step, even when
//! two different layer masks are recorded in one submission.
use super::*;
use crate::renderer::{rows::Rows, world::Plan};
use crate::{
    Assembly, Content, DrawCell, Instance, Material, Mesh, MultiMesh, Node, Part, Surface,
    library::{Glass, Unshaded},
};
use agentengine_core::{Color, Vec3};

mod cases;

impl ScenePass {
    fn plan(&self, view: &View) -> Plan {
        let mut camera = view.clone();
        camera.camera = view.camera.relative(self.batch.origin);
        let eye = crate::renderer::world::View::new(&camera, self.quality.size);
        // The sun looks along with the camera, so that it sees the same nodes.
        let casters = [eye.frustum(eye.near, eye.far).planes.to_vec(), vec![], vec![]];
        self.world.plan_for(&self.materials, &eye, &casters, self.width, Some(&self.batch), [0.; 2])
    }
    /// What the camera sees after culling, solid and transparent, in the order in which it is drawn.
    pub(in crate::renderer) fn order(&self, view: &View) -> [Vec<(crate::NodeId, [usize; 3], u32)>; 2] {
        let plan = self.plan(view);
        [&plan.opaque, &plan.transparent].map(|calls| self.world.drawn(calls))
    }
    /// The same for what is drawn into a shadow map.
    fn casters(&self, view: &View) -> Vec<(crate::NodeId, [usize; 3], u32)> {
        self.world.drawn(&self.plan(view).shadow[0])
    }
}

fn cell(name: &str) -> Option<DrawCell> {
    Some(DrawCell { name: name.into(), door: false })
}

fn mesh(material: &Material) -> Result<Mesh> {
    Mesh::single(Surface {
        positions: vec![Vec3::new(-0.35, -0.32, -2.), Vec3::new(0., 0.4, -2.), Vec3::new(0.35, -0.32, -2.)],
        material: Some(material.clone()),
        ..Surface::default()
    })
}

fn copy(x: f32, y: f32) -> Instance {
    let mut item = Instance::default();
    item.transform.origin = Vec3::new(x, y, 0.);
    item
}

fn same_lists(left: &ScenePass, right: &ScenePass) {
    same_entries(left, right);
    let bounds = |pass: &ScenePass| pass.batch.instances.iter().map(|o| o.aabb).collect::<Vec<_>>();
    assert_eq!(bounds(left), bounds(right));
}

/// All but the bounds that the list began with. Those of a figure or an assembly can be of an earlier picture.
fn same_entries(left: &ScenePass, right: &ScenePass) {
    let a = &left.batch;
    let b = &right.batch;
    let lists = |batch: &Batch| {
        batch.lists.as_ref().unwrap().cells.iter().map(|c| (c.nodes.clone(), c.sizes)).collect::<Vec<_>>()
    };
    assert_eq!(lists(a), lists(b));
    assert_eq!(a.instances.len(), b.instances.len());
    assert_eq!(left.world.items.len(), right.world.items.len());
    for (x, y) in a.instances.iter().zip(&b.instances) {
        assert_eq!((x.id, x.pass, x.pose), (y.id, y.pass, y.pose));
        assert_eq!(a.meshes[x.mesh].key(), b.meshes[y.mesh].key());
        assert_eq!((&x.multimesh, &x.slots), (&y.multimesh, &y.slots));
        let materials = |batch: &Batch, indices: &[Option<usize>]| {
            indices.iter().map(|m| m.map(|i| batch.materials[i].key())).collect::<Vec<_>>()
        };
        assert_eq!(materials(a, &x.materials), materials(b, &y.materials));
        // The physical address is free to differ. The reserved length is not.
        let count = |pass: &ScenePass| pass.world.row_of(x.id).map(|r| r.len());
        assert_eq!(count(left), count(right));
    }
}

fn record(
    gpu: &Gpu,
    graph: &mut Graph,
    renderer: &mut Renderer,
    scene: &Scene,
    views: &[&View; 2],
) -> Result<[(usize, Stats); 2]> {
    assert!(renderer.stream_cells(gpu, scene, views, true)?);
    let mut view = |v: &View| -> Result<_> {
        let stats = renderer.record(gpu, graph, scene, v)?;
        Ok((renderer.last.unwrap(), stats))
    };
    Ok([view(views[0])?, view(views[1])?])
}

#[test]
fn every_step_matches_new_lists_and_new_uploads() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let solid = Material::new(Unshaded { albedo: Color::rgb(0.03, 0.8, 0.48) });
    let glass = |color| Material::new(Glass { albedo: color, unshaded: true, ..Default::default() });
    let red = glass(Color::new(1., 0.02, 0.04, 0.65));
    let blue = glass(Color::new(0.04, 0.15, 1., 0.65));
    let mut two = solid.clone();
    two.next_pass = Some(Arc::new(red.clone()));
    let triangle = mesh(&solid)?;
    // Equal depth, opposite scene and cell order. Swapping these two must
    // visibly change their blend even if the two lists can both be kept.
    let front = scene.add(mesh(&red)?);
    let back = scene.add(mesh(&blue)?);
    scene.set_cell(front, cell("z"));
    scene.set_cell(back, cell("a"));
    let parent = scene.add(Node::default());
    let mut tiles = Vec::new();
    for i in 0..12 {
        let mut tile = Node::from(triangle.clone());
        tile.layers = 1 + i % 3;
        tile.transform.origin = Vec3::new((i % 4) as f32 * 0.78 - 1.17, (i / 4) as f32 * 0.9 - 0.9, 0.);
        let id = scene.child(parent, tile)?;
        scene.set_cell(id, cell(&format!("tile{}", i / 2)));
        tiles.push(id);
    }
    let copies = scene.add(MultiMesh::new(triangle.clone(), vec![copy(-1.6, 0.), copy(1.6, 0.)]));
    scene.set_cell(copies, cell("edge"));
    let outside = scene.add(MultiMesh::new(triangle.clone(), vec![copy(-1.5, 1.2), copy(1.5, 1.2)]));
    let assembly = if gpu.features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE) {
        let parts = [-0.5, 0., 0.5].map(|x| Part { mesh: triangle.clone(), instance: copy(x, -1.2) });
        let id = scene.add(Assembly::new(parts.into())?);
        scene.set_cell(id, cell("bottom"));
        Some(id)
    } else {
        None
    };
    let views = [1, 2].map(|layers| View { layers, ..Default::default() });
    let views = [&views[0], &views[1]];
    for samples in [1, 4] {
        let setup = || -> Result<Renderer> {
            let quality = Quality { size: [128, 96], shadow_size: 64, samples, ..Default::default() };
            let mut r = Renderer::new(&gpu, "", quality)?;
            r.load_cells(&gpu, StreamBudget::default())?;
            r.stream_cells(&gpu, &scene, &views, true)?;
            for v in views {
                r.load(&gpu, &scene, v)?;
            }
            r.finish_loading();
            Ok(r)
        };
        let mut kept = setup()?;
        let mut full = setup()?;
        let pipelines = gpu.pipelines_made();
        let mut seed = 7u64;
        let mut first = Vec::new();
        for step in 0..40 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let i = (seed >> 32) as usize % tiles.len();
            let id = tiles[i];
            match step % 10 {
                0 if step == 0 => scene.order(&[front, back])?,
                1 => scene.order(&[back, front])?,
                2 => scene[id].visible ^= true,
                3 => scene[id].layers = 1 + (step / 10) % 3,
                4 => scene[parent].transform.origin.x += 0.04,
                5 => scene.set_cell(id, cell(&format!("new{i}"))),
                6 => scene[id].material_override = Some(two.clone()),
                7 | 8 => {
                    let node = if step % 10 == 7 { copies } else { outside };
                    let Content::MultiMesh(m) = &mut scene[node].content else { unreachable!() };
                    m.instances[i % 2].transform.origin.y += 0.06;
                }
                9 if let Some(assembly) = assembly => {
                    let Content::Assembly(a) = &mut scene[assembly].content else { unreachable!() };
                    let part = (step % 20 > 10).then(|| Part { mesh: triangle.clone(), instance: copy(0., -1.2) });
                    a.set(1, part)?;
                }
                _ => scene.set_cell(id, cell(&format!("tile{}", i / 2))),
            }
            // Keep the loaded programs, discard every list and cell claim.
            full.last = None;
            full.slots.clear();
            full.cells = Some(Box::new(Cells::new(StreamBudget::default())?));
            let retained = record(&gpu, &mut graph, &mut kept, &scene, &views)?;
            let rebuilt = record(&gpu, &mut graph, &mut full, &scene, &views)?;
            graph.submit(&gpu)?.wait(&gpu)?;
            let report = full.streamed().unwrap();
            assert_eq!(report.lists, report.list_total);
            assert_eq!(kept.streamed().unwrap().list_total, report.list_total);
            for (layer, ((left, a), (right, b))) in retained.into_iter().zip(rebuilt).enumerate() {
                let left = &kept.slots[left].pass;
                let right = &full.slots[right].pass;
                same_lists(left, right);
                assert_eq!((a.draws, a.visible, a.shadow, a.sun_draws), (b.draws, b.visible, b.shadow, b.sun_draws));
                let actual = left.read_back(&gpu)?;
                let expected = right.read_back(&gpu)?;
                let error = actual.iter().zip(&expected).position(|(a, b)| a != b);
                assert_eq!(error, None, "step {step}, view {layer}, samples {samples}");
                if layer == 0 && step == 0 {
                    first = actual;
                } else if layer == 0 && step == 1 {
                    assert!(actual != first, "swapping the two glass surfaces must change their colour");
                }
            }
        }
        assert_eq!(gpu.pipelines_made(), pipelines);
    }
    Ok(())
}

#[test]
fn opposite_arrival_orders_draw_identical_pictures() -> Result<()> {
    use crate::{
        Directional, Shadows,
        library::{Standard, cuboid, sphere},
    };
    use agentengine_core::{Basis, Transform3D};
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let mut view = View::default();
    view.camera.origin = [0., 0., 4.];
    view.environment.background = Color::rgb(0.015, 0.035, 0.08);
    view.environment.ambient = Color::rgb(0.32, 0.36, 0.44);
    view.environment.sun = Some(Directional {
        pose: Transform3D { basis: Basis::from_axis_angle(Vec3::RIGHT, -0.7), ..Transform3D::IDENTITY }.into(),
        energy: 1.8,
        ..Default::default()
    });
    view.environment.shadows = Some(Shadows { distance: 10., ..Default::default() });
    let shapes = [cuboid(Vec3::ONE)?, sphere(0.58, 10)?];
    let mut ids = Vec::new();
    for (i, tint) in [0xea533bff, 0xffb429ff, 0x28c2a6ff, 0x5183ffff, 0xc773eaff].into_iter().enumerate() {
        let paint = Material::new(Standard { albedo: Color::hex(tint), roughness: 0.4, ..Default::default() });
        let x = (i as f32 - 2.) * 1.32;
        let copies = [-1.32, 0., 1.32].map(|y| {
            let mut c = copy(x, y);
            c.transform.basis = Basis::from_axis_angle(Vec3::UP, f64::from(y) * 0.4);
            c
        });
        let mut node = Node::from(MultiMesh::new(shapes[i % 2].clone(), copies.into())).material(paint);
        node.visible = false;
        let id = scene.add(node);
        scene.set_cell(id, cell(&format!("column{i}")));
        ids.push(id);
    }
    for samples in [1, 4] {
        let mut route = |order: &[usize]| -> Result<_> {
            for &id in &ids {
                scene[id].visible = order.is_empty();
            }
            let quality = Quality { size: [256, 192], shadow_size: 128, samples, ..Default::default() };
            let mut r = Renderer::new(&gpu, "", quality)?;
            if let Some(&i) = order.first() {
                scene[ids[i]].visible = true;
            }
            r.load_cells(&gpu, StreamBudget::default())?;
            r.stream_cells(&gpu, &scene, &[&view], true)?;
            r.load(&gpu, &scene, &view)?;
            r.finish_loading();
            let pipelines = gpu.pipelines_made();
            r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            for &i in order.iter().skip(1) {
                scene[ids[i]].visible = true;
                r.stream_cells(&gpu, &scene, &[&view], true)?;
                r.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
                let report = r.streamed().unwrap();
                assert_eq!((report.lists, report.rows), (1, 3));
            }
            assert_eq!(gpu.pipelines_made(), pipelines);
            let first = r.last()?.world.row_of(ids[0]).unwrap().start;
            Ok((first, r.read_back(&gpu)?))
        };
        let (a, east) = route(&[0, 1, 2, 3, 4])?;
        let (b, west) = route(&[4, 3, 2, 1, 0])?;
        let (_, fresh) = route(&[])?;
        assert_ne!(a, b);
        assert!(east.chunks_exact(4).any(|p| p != &east[..4]));
        assert!(east == west && east == fresh, "a different route changed the picture at {samples} samples");
    }
    Ok(())
}

#[test]
fn cancelling_a_replacement_or_failing_a_wait_does_not_publish_partial_rows() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let quality = Quality { size: [64; 2], shadow_size: 64, samples: 1, ..Default::default() };
    let mut r = Renderer::new(&gpu, "", quality)?;
    let mut scene = Scene::new();
    let view = View::default();
    let triangle = mesh(&Material::new(Unshaded::default()))?;
    let original = [copy(-0.8, 0.), copy(0.8, 0.)];
    let id = scene.add(MultiMesh::new(triangle.clone(), original.to_vec()));
    scene.set_cell(id, cell("sides"));
    let centre = scene.add(triangle.clone());
    scene.set_cell(centre, cell("centre"));
    // The mesh and two complete sets of copies can coexist, but no more.
    r.load_cells(&gpu, StreamBudget { per_picture: 16, resident: 144 + 2 * 160, margin: 0 })?;
    let draw = |r: &mut Renderer, graph: &mut Graph, scene: &Scene| -> Result<_> {
        r.draw(&gpu, graph, scene, &view)?.0.wait(&gpu)?;
        r.read_back(&gpu)
    };
    r.stream_cells(&gpu, &scene, &[&view], true)?;
    let initial = draw(&mut r, &mut graph, &scene)?;
    r.finish_loading();
    let pipelines = gpu.pipelines_made();
    let replace = |s: &mut Scene, rows| {
        s[id].content = Content::MultiMesh(MultiMesh::new(triangle.clone(), rows));
    };
    for i in 0..6 {
        replace(&mut scene, vec![copy(0., 0.2 * i as f32); 2]);
        assert!(!r.stream_cells(&gpu, &scene, &[&view], false)?);
        assert!(draw(&mut r, &mut graph, &scene)? == initial);
        let report = r.streamed().unwrap();
        assert_eq!((report.pending, report.lists, report.rows), (1, 0, 0));
        replace(&mut scene, original.to_vec());
        assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
        assert!(draw(&mut r, &mut graph, &scene)? == initial);
        let report = r.streamed().unwrap();
        assert_eq!((report.pending, report.all.staging, report.all.queued), (0, 0, 0));
    }
    replace(&mut scene, vec![Instance::default(); 10]);
    assert!(r.stream_cells(&gpu, &scene, &[&view], true).is_err());
    assert!(r.load(&gpu, &scene, &view).is_err());
    replace(&mut scene, original.to_vec());
    assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
    assert!(draw(&mut r, &mut graph, &scene)? == initial);
    assert_eq!(gpu.pipelines_made(), pipelines);
    Ok(())
}

#[test]
fn a_rejected_or_abandoned_capture_keeps_the_visible_rows_and_surface_revision() -> Result<()> {
    use crate::{
        Air, Range, Tone,
        library::{GradientSky, Standard},
    };
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let quality = Quality { size: [64; 2], shadow_size: 64, samples: 1, ..Default::default() };
    let mut r = Renderer::new(&gpu, "", quality)?;
    let mut scene = Scene::new();
    let paint = Material::new(Standard::default());
    let triangle = mesh(&paint)?;
    let left = scene.add(MultiMesh::new(triangle.clone(), vec![copy(-0.65, 0.)]));
    let right = scene.add(MultiMesh::new(triangle, vec![copy(0.65, 0.)]));
    scene.set_cell(left, cell("a"));
    scene.set_cell(right, cell("z"));
    let mut clear = View::default();
    clear.environment.ambient = Color::WHITE;
    let mut sky = clear.clone();
    sky.environment.sky = Some(Material::new(GradientSky::default()));
    sky.environment.range = Range::Scene { tone: Tone::Agx, exposure: 0. };
    let draw = |r: &mut Renderer, graph: &mut Graph, scene: &Scene, view: &View| {
        r.draw(&gpu, graph, scene, view)?.0.wait(&gpu)?;
        r.read_back(&gpu)
    };
    r.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
    assert!(r.stream_cells(&gpu, &scene, &[&sky], true)?);
    let blue = draw(&mut r, &mut graph, &scene, &sky)?;
    // Fill the second physical row with the first logical cell.
    scene[left].visible = false;
    r.stream_cells(&gpu, &scene, &[&clear], true)?;
    r.load(&gpu, &scene, &clear)?;
    r.finish_loading();
    let pipelines = gpu.pipelines_made();
    scene[left].visible = true;
    r.stream_cells(&gpu, &scene, &[&clear], true)?;
    let black = draw(&mut r, &mut graph, &scene, &clear)?;
    assert!(blue != black);
    let pass = r.last()?;
    assert_eq!(pass.world.row_of(left), Some(1..2));
    assert_eq!(pass.world.row_of(right), Some(0..1));
    let rows = pass.world.rows().clone();
    let revision = pass.world.revision();
    let visible = pass.batch.cells.clone().unwrap();
    let old = paint.revision();
    let red = Texture::rgba8(16, 16, [255, 0, 0, 255].repeat(256))?;
    paint.edit(|p: &mut Standard| p.albedo_texture = red)?;
    assert!(!r.stream_cells(&gpu, &scene, &[&clear], false)?);
    let incoming = &r.cells.as_ref().unwrap().frame;
    assert_eq!((incoming.pending, incoming.waiting.len()), (1, 2));
    assert!(!Arc::ptr_eq(&visible, incoming));
    let mut missing = sky.clone();
    missing.environment.air = Some(Air::default());
    assert!(r.load(&gpu, &scene, &missing).is_err());
    let pass = r.last()?;
    assert_eq!((pass.world.rows(), pass.world.revision()), (&rows, revision));
    assert!(draw(&mut r, &mut graph, &scene, &clear)? == black);

    // The new target can repack the old rows, but cannot publish the new image.
    r.load(&gpu, &scene, &sky)?;
    let receipt = graph.submission();
    r.record(&gpu, &mut graph, &scene, &sky)?;
    graph.begin(&gpu);
    assert!(!receipt.submitted());
    assert!(draw(&mut r, &mut graph, &scene, &sky)? == blue);
    let slot = &r.slots[r.last.unwrap()];
    assert!(Arc::ptr_eq(slot.pass.batch.cells.as_ref().unwrap(), &visible));
    assert_eq!(slot.material_revisions[0], old);
    assert_ne!(slot.pass.world.revision(), revision);
    let report = r.streamed().unwrap();
    assert_eq!((report.list_total, report.lists, report.reused, report.rows), (2, 0, 2, 2));
    assert!(r.stream_cells(&gpu, &scene, &[&sky], true)?);
    let changed = draw(&mut r, &mut graph, &scene, &sky)?;
    assert!(changed != blue);
    assert_eq!(r.slots[r.last.unwrap()].material_revisions[0], paint.revision());
    assert_eq!(gpu.pipelines_made(), pipelines);
    let mut fresh = Renderer::new(&gpu, "", quality)?;
    assert!(draw(&mut fresh, &mut graph, &scene, &sky)? == changed);
    Ok(())
}

#[test]
fn resuming_a_cell_upload_rebuilds_every_pass_of_an_interrupted_patch() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let quality = Quality { size: [64; 2], shadow_size: 64, samples: 1, ..Default::default() };
    let mut r = Renderer::new(&gpu, "", quality)?;
    let mut scene = Scene::new();
    let view = View::default();
    let plain = Material::new(Unshaded { albedo: Color::rgb(0.05, 0.9, 0.2) });
    let mut two = plain.clone();
    two.next_pass = Some(Arc::new(Material::new(Glass { unshaded: true, ..Default::default() })));
    let local = scene.add(MultiMesh::new(mesh(&two)?, vec![copy(-0.6, -0.5)]));
    let cell_copy = scene.add(MultiMesh::new(mesh(&plain)?, vec![copy(0.6, -0.5)]));
    scene.set_cell(cell_copy, cell("right"));
    let draw = |r: &mut Renderer, graph: &mut Graph, scene: &Scene| {
        r.draw(&gpu, graph, scene, &view)?.0.wait(&gpu)?;
        r.read_back(&gpu)
    };
    r.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
    r.stream_cells(&gpu, &scene, &[&view], true)?;
    let old = draw(&mut r, &mut graph, &scene)?;
    let before = r.last()?.world.revision();
    r.finish_loading();
    let pipelines = gpu.pipelines_made();
    // The first copy can be patched in place. The second needs a different
    // streamed source, so the patch stops after editing both local passes.
    for id in [local, cell_copy] {
        let Content::MultiMesh(m) = &mut scene[id].content else { unreachable!() };
        m.instances[0].transform.origin.y = 0.5;
    }
    assert!(!r.stream_cells(&gpu, &scene, &[&view], false)?);
    assert!(draw(&mut r, &mut graph, &scene)? == old);
    assert_eq!(r.last()?.world.revision(), before);
    assert!(r.stream_cells(&gpu, &scene, &[&view], true)?);
    r.load(&gpu, &scene, &view)?;
    let ready = draw(&mut r, &mut graph, &scene)?;
    assert!(ready != old);
    let world = &r.last()?.world;
    assert_ne!(world.revision(), before);
    assert_eq!(world.row_of(local), Some(0..2));
    assert_eq!(world.row_of(cell_copy), Some(2..3));
    let report = r.streamed().unwrap();
    assert_eq!((report.list_total, report.lists, report.reused, report.rows), (2, 2, 0, 3));
    assert_eq!(gpu.pipelines_made(), pipelines);
    let mut fresh = Renderer::new(&gpu, "", quality)?;
    assert!(draw(&mut fresh, &mut graph, &scene)? == ready);
    Ok(())
}
