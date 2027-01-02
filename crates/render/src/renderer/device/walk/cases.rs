//! Kept lists beside figures, cuts, lamps, polish and clouds, always against lists from scratch.
use super::*;
use crate::{
    Bends, Cover, Directional, Figure, Light, Mirrors, MotionVectors, NodeId, Projection, Skin, Spot, Texture,
    library::{Standard, cuboid},
};
use agentengine_core::{Basis, Transform3D, Vec4};

crate::params! {
    /// Its texture says where there are holes, in the shadow too.
    struct Leaf("canopy") {
        eye: Vec3 = Vec3::ZERO,
        distance: f32 = 0.,
        wind: Vec4 = Vec4::ZERO,
        cover: Color = Color::TRANSPARENT,
        through: f32 = 0.,
        faceted: bool = false,
        alpha_cut: f32 = 0.5,
        albedo_texture: Texture = white,
        heights: Texture = white,
    }
}

fn paint(color: Color) -> Material {
    Material::new(Unshaded { albedo: color })
}
fn small(samples: u32) -> Quality {
    Quality { size: [96; 2], shadow_size: 64, samples, ..Default::default() }
}
fn at(x: f32, y: f32, z: f32) -> Transform3D {
    Transform3D { origin: Vec3::new(x, y, z), ..Transform3D::IDENTITY }
}
/// One joint moves all of it.
fn figure(mesh: Mesh) -> Result<Figure> {
    let count = mesh.surfaces()[0].positions.len();
    let bends = Bends { joints: vec![[0; 4]; count], weights: vec![[1., 0., 0., 0.]; count], ..Default::default() };
    Ok(Skin::new(mesh, vec![bends], 1)?.figure())
}

/// The same entries, drawn in the same order. What is culled has the bounds of this picture. Only an assembly
/// that was changed in place can have wider ones, and then be drawn where a new list would skip it.
fn same(kept: &ScenePass, full: &ScenePass, view: &View) {
    same_entries(kept, full);
    let mut wide = std::collections::HashSet::new();
    for ((a, b), o) in kept.world.boxes().zip(full.world.boxes()).zip(&full.batch.instances) {
        let around = (0..3).all(|i| a[0][i] <= b[0][i] && a[1][i] >= b[1][i]);
        assert!(a == b || o.assembly && around, "the bounds of {:?}: {a:?}, {b:?}", o.id);
        if a != b {
            wide.insert(o.id);
        }
    }
    let order = |pass: &ScenePass| {
        let [solid, clear] = pass.order(view);
        [solid, clear, pass.casters(view)].map(|mut calls| {
            calls.retain(|(id, ..)| !wide.contains(id));
            calls
        })
    };
    assert_eq!(order(kept), order(full));
}

struct Pair {
    kept: Renderer,
    full: Renderer,
    graph: Graph,
}

impl Pair {
    fn new(gpu: &Gpu, scene: &Scene, view: &View, quality: Quality) -> Result<Self> {
        let make = || -> Result<Renderer> {
            let mut r = Renderer::new(gpu, "", quality)?;
            r.load_cells(gpu, StreamBudget::default())?;
            r.stream_cells(gpu, scene, &[view], true)?;
            r.load(gpu, scene, view)?;
            r.finish_loading();
            Ok(r)
        };
        Ok(Self { kept: make()?, full: make()?, graph: Graph::new(gpu, 0)? })
    }

    fn draw(&mut self, gpu: &Gpu, scene: &Scene, view: &View) -> Result<[Vec<u8>; 2]> {
        let mut pictures = [vec![], vec![]];
        for (r, picture) in [&mut self.kept, &mut self.full].into_iter().zip(&mut pictures) {
            assert!(r.stream_cells(gpu, scene, &[view], true)?);
            r.draw(gpu, &mut self.graph, scene, view)?.0.wait(gpu)?;
            if let Some(motion) = r.recorded_motion() {
                motion.presented();
            }
            *picture = r.read_back(gpu)?;
        }
        same(self.kept.last()?, self.full.last()?, view);
        Ok(pictures)
    }

    /// Draw with the lists that were kept and with new ones, and compare both.
    fn agrees(&mut self, gpu: &Gpu, scene: &Scene, view: &View, step: &str) -> Result<Vec<u8>> {
        self.full.last = None;
        self.full.slots.clear();
        self.full.cells = Some(Box::new(Cells::new(StreamBudget::default())?));
        let [kept, full] = self.draw(gpu, scene, view)?;
        assert!(kept == full, "{step}: the kept lists draw another picture");
        Ok(kept)
    }

    /// The same, but the new lists keep the history of motion, as the renderer did before it kept any list.
    fn moves(&mut self, gpu: &Gpu, scene: &Scene, view: &View, step: &str) -> Result<Vec<u8>> {
        // Motion is measured in another way for lists that are made and for those that still match, and the two
        // round differently. Cells that are not known never match, so both sides make their lists here.
        for slot in self.kept.slots.iter_mut().chain(&mut self.full.slots) {
            slot.pass.batch.cells = None;
        }
        for slot in &mut self.full.slots {
            slot.pass.batch.lists = None;
        }
        let [kept, full] = self.draw(gpu, scene, view)?;
        assert!(kept == full, "{step}: the kept lists move in another way");
        Ok(kept)
    }

    fn row(&self, id: NodeId) -> Result<Option<std::ops::Range<u32>>> {
        Ok(self.kept.last()?.world.row_of(id))
    }
}

fn differ(a: &[u8], b: &[u8]) -> usize {
    a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a != b).count()
}

/// `Scene` gives the last free index to the next node. The cell, the index and
/// the mesh are the same here, so only the serial tells the two nodes apart.
#[test]
fn a_node_in_a_freed_place_inherits_neither_list_nor_motion() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let mut view = View::default();
    let shape = mesh(&paint(Color::WHITE))?;
    let tile = |scene: &mut Scene, x: f32, name: &str, color| {
        let id = scene.add(Node::from(shape.clone()).material(paint(color)).at(at(x, 0., 0.)));
        scene.set_cell(id, cell(name));
        id
    };
    let mut last = tile(&mut scene, -0.6, "a", Color::RED);
    tile(&mut scene, 0.6, "a", Color::BLUE);
    let mut pair = Pair::new(&gpu, &scene, &view, small(1))?;
    let mut before = pair.agrees(&gpu, &scene, &view, "start")?;
    for (i, color) in [Color::GREEN, Color::WHITE, Color::RED].into_iter().enumerate() {
        scene.remove(last);
        let next = tile(&mut scene, -0.6, "a", color);
        assert_ne!(last, next);
        last = next;
        let now = pair.agrees(&gpu, &scene, &view, &format!("reuse {i}"))?;
        assert!(now != before, "the new node looks like the one that left");
        before = now;
    }
    // A node of another cell takes the row. It was nowhere before, so it has no motion of its own.
    view.environment.vectors = Some(Arc::new(MotionVectors { overlay: true, ..Default::default() }));
    let mut pair = Pair::new(&gpu, &scene, &view, small(1))?;
    pair.moves(&gpu, &scene, &view, "first")?;
    let still = pair.moves(&gpu, &scene, &view, "still")?;
    let row = pair.row(last)?;
    scene.remove(last);
    let next = tile(&mut scene, -0.6, "z", Color::RED);
    let fresh = pair.moves(&gpu, &scene, &view, "a row changes its owner")?;
    assert_eq!(pair.row(next)?, row);
    assert!(differ(&still, &fresh) > 50, "the new node has the motion of the old one");
    scene[next].transform.origin.x -= 0.1;
    pair.moves(&gpu, &scene, &view, "it moves by itself")?;
    Ok(())
}

/// Objects outside cells are kept too. The part moves far from the first
/// bounds, and then the parent brings it into view in the picture in which a
/// neighbour arrives. Bounds that are too old would cull it.
#[test]
fn an_assembly_outside_cells_keeps_no_old_bounds() -> Result<()> {
    let gpu = Gpu::headless()?;
    if !gpu.features.contains(wgpu::Features::INDIRECT_FIRST_INSTANCE) {
        return Ok(());
    }
    let mut scene = Scene::new();
    let view = View::default();
    let shape = mesh(&paint(Color::RED))?;
    let parent = scene.add(Node::default());
    let part = |x| Part { mesh: shape.clone(), instance: copy(x, 0.) };
    let assembly = scene.child(parent, Assembly::new(vec![part(0.)])?)?;
    let neighbour = scene.add(mesh(&paint(Color::BLUE))?);
    scene.set_cell(neighbour, cell("a"));
    scene[neighbour].transform.origin.y = 0.9;
    scene[neighbour].visible = false;
    let mut pair = Pair::new(&gpu, &scene, &view, small(1))?;
    pair.agrees(&gpu, &scene, &view, "start")?;
    let Content::Assembly(a) = &mut scene[assembly].content else { unreachable!() };
    a.set(0, Some(part(30.)))?;
    pair.agrees(&gpu, &scene, &view, "the part leaves the picture")?;
    scene[parent].transform.origin.x = -30.;
    scene[neighbour].visible = true;
    let pixels = pair.agrees(&gpu, &scene, &view, "the parent brings it back")?;
    let red = pixels.chunks_exact(4).filter(|p| p[0] > 100 && p[2] < 100).count();
    assert!(red > 20, "the assembly was culled");
    Ok(())
}

#[test]
fn changing_an_explicit_box_updates_culling_without_moving_a_row() -> Result<()> {
    let gpu = Gpu::headless()?;
    let view = View::default();
    let shape = mesh(&paint(Color::GREEN))?;
    let here = shape.bounds();
    let away = agentengine_core::Aabb { position: here.position + Vec3::RIGHT * 50., ..here };
    for atlas in [false, true] {
        let mut scene = Scene::new();
        let first = scene.add(shape.clone());
        let later = scene.add(Node::from(shape.clone()).at(at(0.8, 0., 0.)));
        scene.set_cell(first, cell("tile"));
        scene.set_cell(later, cell("tile"));
        scene[first].bounds = Some(here);
        if atlas {
            for x in [-1., 1.] {
                let spot = Some(Spot { shadow: true, angle: 42., attenuation: 1. });
                scene.add(Node::from(Light { spot, range: 12., ..Default::default() }).at(at(x, 0., 1.)));
            }
        }
        let mut pair = Pair::new(&gpu, &scene, &view, Quality { exact: true, ..small(1) })?;
        let both = pair.agrees(&gpu, &scene, &view, "both")?;
        let lists = pair.kept.rebuilds();
        scene[first].bounds = Some(away);
        assert!(pair.agrees(&gpu, &scene, &view, "outside")? != both);
        assert_eq!(pair.kept.rebuilds(), lists);
        assert_eq!(pair.kept.streamed().unwrap().rows, 0);
        // If a later edit stops the patch, the new list may keep the first object's
        // surfaces. Its old world bounds must not survive that reuse.
        scene[first].bounds = Some(here);
        scene[later].priority += 1;
        assert!(pair.agrees(&gpu, &scene, &view, "inside after a rebuild")? == both);
        assert!(pair.kept.rebuilds() > lists);
        scene[first].bounds = None;
        pair.agrees(&gpu, &scene, &view, "automatic bounds")?;
    }
    Ok(())
}

/// One lamp with a shadow has its own map. A second one moves both into the atlas, which turns
/// off both kinds of reuse in `World::new`. Go there and back while other cells come and go.
/// `exact` draws every map that has changed at once, so no budget can differ between the two. The leaf
/// changes its texture, and with it its shadow, while its cell stays as it is.
#[test]
fn lamps_that_come_and_go_with_their_cells_leave_no_old_flags() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let mut view = View::default();
    view.camera.origin = [0., 0., 4.];
    view.environment.ambient = Color::rgb(0.1, 0.1, 0.1);
    let grey = Material::new(Standard { albedo: Color::rgb(0.8, 0.7, 0.6), ..Default::default() });
    let mut boxes = Vec::new();
    for i in 0..4 {
        let place = at(i as f32 - 1.5, 0., i as f32 * -0.4);
        let id = scene.add(Node::from(cuboid(Vec3::ONE * 0.6)?).material(grey.clone()).at(place));
        scene.set_cell(id, cell(&format!("box{i}")));
        boxes.push(id);
    }
    let leaf = Material::new(Leaf::default());
    let held = scene.add(Node::from(cuboid(Vec3::ONE * 0.5)?).material(leaf.clone()).at(at(0., 0.3, 1.5)));
    scene.set_cell(held, cell("leaf"));
    let lamps = [0, 1].map(|i| {
        let spot = Some(Spot { shadow: true, angle: 42., attenuation: 1. });
        let light = Light { spot, range: 12., energy: 4., ..Light::default() };
        let id = scene.add(Node::from(light).at(at(i as f32 * 2. - 1., 0.4, 4.)));
        scene.set_cell(id, cell(&format!("box{i}")));
        id
    });
    let mut pair = Pair::new(&gpu, &scene, &view, Quality { exact: true, ..small(1) })?;
    let steps = [
        ("both lamps", None),
        ("one lamp leaves", Some(lamps[1])),
        ("a box leaves", Some(boxes[2])),
        ("no lamp", Some(lamps[0])),
        ("another box leaves", Some(boxes[0])),
        ("a lamp returns", Some(lamps[0])),
        ("the first box returns", Some(boxes[0])),
        ("both lamps again", Some(lamps[1])),
        ("everything is back", Some(boxes[2])),
    ];
    let mut pictures = Vec::new();
    for (step, id) in steps {
        if let Some(id) = id {
            scene[id].visible ^= true;
        }
        pictures.push(pair.agrees(&gpu, &scene, &view, step)?);
    }
    assert!(pictures.first() == pictures.last(), "there and back changed the picture");
    assert!(pictures[0] != pictures[1], "the second lamp lights nothing");
    let hole = Texture::rgba8(1, 1, vec![255, 255, 255, 0])?;
    for (step, texture) in [("the leaf is all hole", hole), ("the leaf is whole", Texture::WHITE)] {
        leaf.edit(|l: &mut Leaf| l.albedo_texture = texture)?;
        pictures.push(pair.agrees(&gpu, &scene, &view, step)?);
    }
    let [.., before, hole, after] = &pictures[..] else { unreachable!() };
    assert!(differ(before, hole) > 100 && before == after);
    Ok(())
}

/// The panel of a door waits for its copies. The list of before is drawn for many pictures, and a
/// figure walks into view meanwhile, far from the bounds that this list began with.
#[test]
fn a_figure_walks_past_a_panel_that_waits_for_its_upload() -> Result<()> {
    let gpu = Gpu::headless()?;
    let view = View::default();
    let walker = figure(mesh(&paint(Color::GREEN))?)?;
    let shape = mesh(&paint(Color::RED))?;
    let build = |y: f32| {
        let mut scene = Scene::new();
        let panel = scene.add(MultiMesh::new(shape.clone(), vec![copy(-0.7, y), copy(0.7, y)]));
        scene.set_cell(panel, cell("door"));
        let id = scene.add(walker.mesh());
        scene.set_cell(id, cell("hall"));
        (scene, panel, id)
    };
    for samples in [1, 4] {
        walker.pose(&[at(50., 0., 0.)], &[])?;
        let (mut scene, panel, id) = build(-0.6);
        let mut graph = Graph::new(&gpu, 0)?;
        let mut r = Renderer::new(&gpu, "", small(samples))?;
        r.load_cells(&gpu, StreamBudget { per_picture: 16, ..Default::default() })?;
        r.stream_cells(&gpu, &scene, &[&view], true)?;
        r.load(&gpu, &scene, &view)?;
        r.finish_loading();
        let mut draw = |scene: &Scene, y: f32, exact| -> Result<_> {
            let ready = r.stream_cells(&gpu, scene, &[&view], exact)?;
            r.draw(&gpu, &mut graph, scene, &view)?.0.wait(&gpu)?;
            let picture = r.read_back(&gpu)?;
            // The same moment without a queue, and with the panel that should be seen.
            let (scene, ..) = build(y);
            let mut fresh = Renderer::new(&gpu, "", small(samples))?;
            fresh.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
            assert!(picture == fresh.read_back(&gpu)?, "panel at {y}, {samples} samples");
            let seen = r.last()?.order(&view)[0].iter().any(|(node, ..)| *node == id);
            Ok((ready, seen, picture))
        };
        let (ready, seen, mut last) = draw(&scene, -0.6, true)?;
        assert!(ready && !seen);
        scene.remove(panel);
        let next = scene.add(MultiMesh::new(shape.clone(), vec![copy(-0.7, 0.6), copy(0.7, 0.6)]));
        scene.set_cell(next, cell("door"));
        scene.order(&[next, id])?;
        for x in [0.5, 0., -0.5] {
            walker.pose(&[at(x, 0., 0.)], &[])?;
            let (ready, seen, picture) = draw(&scene, -0.6, false)?;
            assert!(!ready && seen && picture != last);
            last = picture;
        }
        walker.pose(&[at(0.2, 0., 0.)], &[])?;
        let (ready, seen, picture) = draw(&scene, 0.6, true)?;
        assert!(ready && seen && picture != last);
    }
    Ok(())
}

/// Beyond 16 km the floating origin moves with the camera, and every pose with it. A cut comes there in
/// the picture in which cells come and go, and once without moving the camera at all.
#[test]
fn a_cut_leaves_nothing_of_the_old_place() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let shape = mesh(&paint(Color::WHITE))?;
    let far = 40_960.;
    let mut tiles = Vec::new();
    for (i, x) in [-0.6, 0.6, far - 0.6, far + 0.6].into_iter().enumerate() {
        let color = [Color::RED, Color::GREEN, Color::BLUE, Color::WHITE][i];
        let copies = MultiMesh::new(shape.clone(), vec![copy(0., -0.4), copy(0., 0.4)]);
        let id = scene.add(Node::from(copies).material(paint(color)).at(at(x, 0., 0.)));
        scene.set_cell(id, cell(&format!("tile{i}")));
        tiles.push(id);
    }
    let vectors = |cut| Some(Arc::new(MotionVectors { cut, overlay: true, ..Default::default() }));
    let mut view = View::default();
    view.environment.vectors = vectors(true);
    for samples in [1, 4] {
        let mut pair = Pair::new(&gpu, &scene, &view, small(samples))?;
        let mut step = |scene: &mut Scene, x: f32, cut, flip: &[usize], name: &str| {
            for &i in flip {
                scene[tiles[i]].visible ^= true;
            }
            let mut view = view.clone();
            view.camera.origin[0] = f64::from(x);
            view.environment.vectors = vectors(cut);
            // After a cut there is no history, so not even that may differ from a new renderer.
            if cut {
                pair.agrees(&gpu, scene, &view, name)?
            } else {
                pair.moves(&gpu, scene, &view, name)?
            };
            pair.moves(&gpu, scene, &view, name)
        };
        step(&mut scene, 0., true, &[2], "start")?;
        scene[tiles[0]].transform.origin.y += 0.1;
        step(&mut scene, 0., false, &[], "a tile moves")?;
        scene[tiles[1]].transform.origin.y += 0.1;
        step(&mut scene, 0., true, &[2], "a cut in place")?;
        let there = step(&mut scene, far, true, &[0], "a cut to the far place")?;
        assert!(there.chunks_exact(4).any(|p| p != &there[..4]), "nothing at the far place");
        step(&mut scene, far, false, &[3], "a tile leaves there")?;
        step(&mut scene, 0., true, &[0, 3], "a cut back")?;
        step(&mut scene, 0., false, &[], "still")?;
        for i in 0..2 {
            scene[tiles[i]].transform.origin.y = 0.;
        }
    }
    Ok(())
}

/// A shot beside the window records a tick twice before the first of the two is submitted. They have lists of
/// their own, and each goes on from what it kept itself, which can be some steps old.
#[test]
fn two_pictures_in_one_tick_keep_their_own_lists() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let mut scene = Scene::new();
    let view = View::default();
    let walker = figure(mesh(&paint(Color::GREEN))?)?;
    let shape = mesh(&paint(Color::WHITE))?;
    let mut tiles = Vec::new();
    for i in 0..5 {
        let copies = MultiMesh::new(shape.clone(), vec![copy(0., -0.7), copy(0., 0.7)]);
        let color = Color::hex([0xea533bff, 0xffb429ff, 0x28c2a6ff, 0x5183ffff, 0xc773eaff][i]);
        let id = scene.add(Node::from(copies).material(paint(color)).at(at(i as f32 * 0.5 - 1., 0., 0.)));
        scene.set_cell(id, cell(&format!("tile{i}")));
        tiles.push(id);
    }
    let id = scene.add(walker.mesh());
    scene.set_cell(id, cell("hall"));
    let Pair { mut kept, mut full, .. } = Pair::new(&gpu, &scene, &view, small(1))?;
    let mut slots = std::collections::HashSet::new();
    for step in 0..8 {
        scene[tiles[step % 5]].visible ^= true;
        scene[tiles[(step + 2) % 5]].transform.origin.y += 0.1;
        walker.pose(&[at(step as f32 * 0.2 - 0.7, 0., 0.)], &[])?;
        let mut recorded = Vec::new();
        // In some ticks only one picture is taken, so that the lists of the other one get old.
        for _ in 0..1 + usize::from(step % 3 != 1) {
            assert!(kept.stream_cells(&gpu, &scene, &[&view], true)?);
            kept.record(&gpu, &mut graph, &scene, &view)?;
            recorded.push(kept.last.unwrap());
        }
        graph.submit(&gpu)?.wait(&gpu)?;
        slots.extend(recorded.iter().copied());
        assert!(recorded.windows(2).all(|two| two[0] != two[1]), "two recordings share their buffers");
        full.last = None;
        full.slots.clear();
        full.cells = Some(Box::new(Cells::new(StreamBudget::default())?));
        full.stream_cells(&gpu, &scene, &[&view], true)?;
        full.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        for slot in recorded {
            let pass = &kept.slots[slot].pass;
            same(pass, full.last()?, &view);
            assert!(pass.read_back(&gpu)? == full.read_back(&gpu)?, "step {step}, slot {slot}");
        }
    }
    assert_eq!(slots.len(), 2);
    Ok(())
}

/// The second drawing takes the same bent vertices and rows as the first one, wherever they lie now.
#[test]
fn a_polished_figure_keeps_its_reflection_when_its_neighbours_change() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let mut view = View {
        camera: at(0., 1., 4.).into(),
        projection: Projection::Perspective { fov_y: 60. },
        ..Default::default()
    };
    view.environment.mirrors = Some(Mirrors { screen: true, ..Default::default() });
    let mut metal = Material::new(Standard { metallic: 1., roughness: 0.06, ..Default::default() });
    let dull = metal.clone();
    metal.polish = true;
    let slab = cuboid(Vec3::new(10., 0.2, 12.))?;
    let sheet = |material: &Material| -> Result<Mesh> {
        let mut surface = slab.surfaces()[0].clone();
        surface.material = Some(material.clone());
        Mesh::single(surface)
    };
    let floor = figure(sheet(&metal)?)?;
    let id = scene.add(floor.mesh());
    scene.set_cell(id, cell("m"));
    // The same material without the mark, so only the mark tells the two apart.
    let plain = scene.add(Node::from(sheet(&dull)?).at(at(0., -1., 0.)));
    scene.set_cell(plain, cell("a"));
    // Not bent, so its list is kept as a whole.
    let shelf = scene.add(Node::from(sheet(&metal)?).at(at(9.5, 0.4, 0.)));
    scene.set_cell(shelf, cell("n"));
    let mut posts = Vec::new();
    for (i, color) in [Color::RED, Color::GREEN, Color::BLUE].into_iter().enumerate() {
        let post = Node::from(cuboid(Vec3::new(0.5, 1.6, 0.4))?).material(paint(color));
        let post = scene.add(post.at(at(i as f32 * 0.9 - 0.9, 0.8, 0.)));
        scene.set_cell(post, cell(["b", "k", "z"][i]));
        posts.push(post);
    }
    for samples in [1, 4] {
        floor.pose(&[at(0., -0.1, 0.)], &[])?;
        let mut pair = Pair::new(&gpu, &scene, &view, small(samples))?;
        let first = pair.agrees(&gpu, &scene, &view, "start")?;
        pair.kept.skip = Some("polish".into());
        pair.full.skip = Some("polish".into());
        let without = pair.agrees(&gpu, &scene, &view, "no reflection")?;
        assert!(differ(&first, &without) > 200, "nothing is reflected");
        (pair.kept.skip, pair.full.skip) = (None, None);
        for (step, i) in [0, 2, 0, 1, 2, 1].into_iter().enumerate() {
            scene[posts[i]].visible ^= true;
            if step == 3 {
                scene[plain].visible ^= true;
            }
            floor.pose(&[at(0., -0.1 - 0.02 * (step % 2) as f32, 0.)], &[])?;
            pair.agrees(&gpu, &scene, &view, &format!("step {step} at {samples} samples"))?;
            let [kept, full] = [&pair.kept, &pair.full].map(|r| r.polish().expect("a reflection"));
            assert_eq!(kept, full);
            assert_eq!(kept.draws, 2, "the floor and the shelf");
        }
        scene[plain].visible ^= true;
    }
    Ok(())
}

/// Clouds drift over cells that come and go. One card is seen from its front only, one from both sides, and both
/// throw their shadow.
#[test]
fn clouds_and_thin_cards_look_the_same_over_kept_cells() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let mut view = View { camera: at(0., 3., 5.).looking_at(Vec3::ZERO, Vec3::UP).into(), ..Default::default() };
    view.environment.ambient = Color::rgb(0.1, 0.1, 0.1);
    view.environment.sun = Some(Directional {
        pose: Transform3D { basis: Basis::from_axis_angle(Vec3::RIGHT, -0.9), ..Transform3D::IDENTITY }.into(),
        ..Default::default()
    });
    view.environment.shadows = Some(crate::Shadows { distance: 20., ..Default::default() });
    let cover = Cover { amount: 0.5, size: 24., height: 40., shade: 0.9, seed: 13, ..Default::default() };
    view.environment.cover = Some(cover);
    let grey = Material::new(Standard { albedo: Color::rgb(0.8, 0.8, 0.8), ..Default::default() });
    let floor = scene.add(Node::from(cuboid(Vec3::new(9., 0.1, 9.))?).material(grey.clone()));
    scene.set_cell(floor, cell("m"));
    let mut cards = Vec::new();
    for i in 0..6 {
        let turn = Basis::from_axis_angle(Vec3::UP, f64::from(i) * 0.9);
        let place = Transform3D { basis: turn, origin: Vec3::new(i as f32 * 0.8 - 2., 0.8, 1.2) };
        let mut card = Node::from(mesh(&grey)?).at(place);
        if i % 2 == 1 {
            card.shadow = crate::Shadow::DoubleSided;
        }
        let id = scene.add(card);
        scene.set_cell(id, cell(&format!("card{i}")));
        cards.push(id);
    }
    for samples in [1, 4] {
        let mut pair = Pair::new(&gpu, &scene, &view, small(samples))?;
        let mut last = pair.agrees(&gpu, &scene, &view, "start")?;
        for step in 0..7 {
            scene[cards[step * 5 % 6]].visible ^= true;
            let x = step as f64 * 3.;
            view.environment.cover = Some(Cover { offset: [[x, 0.], [0., -x]], ..cover });
            let now = pair.agrees(&gpu, &scene, &view, &format!("step {step} at {samples} samples"))?;
            assert!(now != last);
            last = now;
        }
    }
    Ok(())
}

/// Panes of glass at the same distance blend in the order of the scene. Walk along the cells and back, so that
/// the same place is seen with rows from either side.
#[test]
fn the_way_back_past_the_same_cells_draws_the_same() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let view = View::default();
    let mut cells = Vec::new();
    for i in 0..8usize {
        let color = Color::hex([0xea533bff, 0xffb429ff, 0x28c2a6ff, 0x5183ffff][i % 4]);
        let glass = Material::new(Glass {
            albedo: Color::new(color.r, color.g, color.b, 0.6),
            unshaded: true,
            ..Default::default()
        });
        let mut two = glass.clone();
        two.next_pass = Some(Arc::new(glass.clone()));
        let pane = scene.add(Node::from(mesh(&if i % 3 == 0 { two } else { glass })?));
        // A cell never has as many copies as the one whose rows it takes.
        let copies = (0..1 + i * 3 % 4).map(|k| copy(i as f32 * 0.2 - 0.7, k as f32 * 0.4 - 0.9)).collect();
        let solid = scene.add(Node::from(MultiMesh::new(mesh(&paint(color))?, copies)));
        // The names run against the order of the scene.
        for id in [pane, solid] {
            scene.set_cell(id, cell(&format!("cell{}", 7 - i)));
            scene[id].visible = i < 3;
        }
        cells.push([pane, solid]);
    }
    for samples in [1, 4] {
        for nodes in &cells {
            nodes.iter().for_each(|&id| scene[id].visible = true);
        }
        let mut pair = Pair::new(&gpu, &scene, &view, small(samples))?;
        let mut there = Vec::new();
        for place in (0..6).chain((0..6).rev()) {
            for (i, nodes) in cells.iter().enumerate() {
                nodes.iter().for_each(|&id| scene[id].visible = (place..place + 3).contains(&i));
            }
            let picture = pair.agrees(&gpu, &scene, &view, &format!("place {place} at {samples} samples"))?;
            let rows = pair.row(cells[place + 1][1])?;
            if there.len() == place && there.len() < 6 {
                there.push((picture, rows));
            } else {
                assert!(there[place].0 == picture, "the way back past {place} looks different");
                there[place].1 = there[place].1.take().filter(|r| Some(r) == rows.as_ref());
            }
        }
        assert!(there.iter().any(|(_, rows)| rows.is_none()), "no row lies elsewhere on the way back");
    }
    Ok(())
}

/// Shaders, textures, materials and meshes get their numbers from cell to cell. The names of the cells must not decide
/// what hides what: solids and casters are drawn in the order of the scene, as without cells.
#[test]
fn the_names_of_cells_do_not_change_the_order_of_drawing() -> Result<()> {
    let gpu = Gpu::headless()?;
    let view = View::default();
    let mut scene = Scene::new();
    let textures = [Texture::rgba8(1, 1, vec![200; 4])?, Texture::rgba8(1, 1, vec![255; 4])?];
    let materials: Vec<_> = (0..8)
        .map(|i| {
            let albedo_texture = textures[i / 2 % 2].clone();
            if i < 4 {
                let albedo = Color::hex([0xea533bff, 0xffb429ff, 0x28c2a6ff, 0x5183ffff][i]);
                Material::new(Standard { albedo, albedo_texture, ..Default::default() })
            } else {
                Material::new(Leaf { albedo_texture, through: i as f32 * 0.1, ..Default::default() })
            }
        })
        .collect();
    let meshes = (0..3).map(|_| mesh(&paint(Color::WHITE))).collect::<Result<Vec<_>>>()?;
    let nodes: Vec<_> = (0..30)
        .map(|i| {
            let node = Node::from(meshes[i * 2 % 3].clone()).material(materials[(i * 3 + 5) % 8].clone());
            scene.add(node.at(at(i as f32 * 0.04 - 0.6, 0., 0.)))
        })
        .collect();
    let mut drawn = |names: Option<&dyn Fn(usize) -> usize>| -> Result<_> {
        let mut renderer = Renderer::new(&gpu, "", small(1))?;
        if let Some(name) = names {
            for (i, &id) in nodes.iter().enumerate() {
                scene.set_cell(id, cell(&format!("{:02}", name(i))));
            }
            renderer.load_cells(&gpu, StreamBudget::default())?;
            renderer.stream_cells(&gpu, &scene, &[&view], true)?;
        }
        renderer.load(&gpu, &scene, &view)?;
        renderer.finish_loading();
        renderer.draw(&gpu, &mut Graph::new(&gpu, 0)?, &scene, &view)?.0.wait(&gpu)?;
        let pass = renderer.last()?;
        let [solid, clear] = pass.order(&view);
        Ok([solid, clear, pass.casters(&view)].map(|calls| calls.into_iter().map(|(id, ..)| id).collect::<Vec<_>>()))
    };
    let whole = drawn(None)?;
    assert_eq!(whole.each_ref().map(Vec::len), [30, 0, 30]);
    let names: [&dyn Fn(usize) -> usize; 4] = [&|i| i, &|i| 29 - i, &|i| i * 7 % 30, &|i| i * 5 % 6];
    for (i, name) in names.into_iter().enumerate() {
        assert_eq!(drawn(Some(name))?, whole, "names {i}");
    }
    Ok(())
}

/// A cell that was kept has the ranks of an older list, and then something in front of it in the scene uses its last
/// material, texture and mesh first.
#[test]
fn kept_cells_follow_a_new_order_of_first_use() -> Result<()> {
    let gpu = Gpu::headless()?;
    let view = View::default();
    let mut scene = Scene::new();
    let looks: Vec<_> = [100, 150, 200, 250]
        .into_iter()
        .map(|grey| {
            let albedo_texture = Texture::rgba8(1, 1, vec![grey, grey, grey, 255])?;
            let look = Material::new(Standard { albedo_texture, ..Default::default() });
            Ok((mesh(&paint(Color::WHITE))?, look))
        })
        .collect::<Result<_>>()?;
    let add = |scene: &mut Scene, look: usize, name: &str| {
        let (mesh, material) = &looks[look];
        let place = at(look as f32 * 0.3 - 0.5, name.len() as f32 * 0.1, 0.);
        let id = scene.add(Node::from(mesh.clone()).material(material.clone()).at(place));
        scene.set_cell(id, cell(name));
        id
    };
    let first = [3, 2, 1].map(|look| add(&mut scene, look, "first"));
    for (look, name) in ["d", "c", "b", "a"].into_iter().enumerate() {
        add(&mut scene, look, name);
    }
    first.iter().for_each(|&id| scene[id].visible = false);
    let mut pair = Pair::new(&gpu, &scene, &view, small(1))?;
    pair.agrees(&gpu, &scene, &view, "start")?;
    for id in first {
        scene[id].visible = true;
        pair.agrees(&gpu, &scene, &view, "one more in front")?;
    }
    for id in first {
        scene[id].visible = false;
        pair.agrees(&gpu, &scene, &view, "one less in front")?;
    }
    Ok(())
}

#[test]
fn topology_trace_names_the_member_removed_from_the_other_layer() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let shape = mesh(&paint(Color::WHITE))?;
    let [x, a] = [2, 1].map(|layers| {
        let id = scene.add(Node { layers, ..Node::from(shape.clone()) });
        scene.set_cell(id, cell("tile"));
        id
    });
    let views = [1, 2].map(|layers| View { layers, ..View::default() });
    let mut r = Renderer::new(&gpu, "", small(1))?;
    r.load_cells(&gpu, StreamBudget::default())?;
    let mut list = |scene: &Scene| -> Result<Batch> {
        r.stream_cells(&gpu, scene, &[&views[0], &views[1]], true)?;
        let stream = Stream { cells: Some(r.cells.as_ref().unwrap().frame.clone()), ..Default::default() };
        Ok(Batch::new(scene, &views[0], &stream, Default::default(), None))
    };
    let old = list(&scene)?;
    scene.remove(x);
    let new = list(&scene)?;
    assert_eq!(old.instances[0].id, a);
    assert_eq!(new.instances[0].id, a);
    assert_eq!(Rebuild::View("cell topology").detail(&old, &new), format!("removed {x:?}"));
    Ok(())
}

/// A resident set can start moving after loading. A new view and a new list
/// must see the latest positions even though the shared source never changed.
#[test]
fn live_cell_copies_move_one_row_at_a_time() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let view = View::default();
    let shape = mesh(&paint(Color::GREEN))?;
    let copies = scene.add(MultiMesh::new(shape.clone(), vec![copy(-0.8, 0.), copy(0., 0.), copy(0.8, 0.)]));
    scene.set_cell(copies, cell("tile"));
    let mut pair = Pair::new(&gpu, &scene, &view, small(1))?;
    let mut last = pair.agrees(&gpu, &scene, &view, "before motion")?;
    let lists = pair.kept.rebuilds();
    scene.set_live_copies(copies, true);
    for y in [0.5, -0.5, 0.25] {
        let Content::MultiMesh(m) = &mut scene[copies].content else { unreachable!() };
        m.instances[1] = copy(0., y);
        let kept = &mut pair.kept;
        assert!(kept.stream_cells(&gpu, &scene, &[&view], false)?);
        kept.draw(&gpu, &mut pair.graph, &scene, &view)?.0.wait(&gpu)?;
        let current = kept.read_back(&gpu)?;
        assert!(current != last);
        assert_eq!(kept.rebuilds(), lists);
        let report = kept.streamed().unwrap();
        assert_eq!((report.all.uploaded, report.pending, report.lists, report.rows), (0, 0, 0, 1));
        last = pair.agrees(&gpu, &scene, &view, "after motion")?;
        assert!(last == current);
    }
    let second = View { layers: 1, ..view.clone() };
    assert!(pair.agrees(&gpu, &scene, &second, "new view")? == last);
    let other = scene.add(Node::from(shape).at(at(0., -0.8, 0.)));
    scene.set_cell(other, cell("tile"));
    assert!(pair.agrees(&gpu, &scene, &view, "another member")? != last);
    Ok(())
}

#[test]
fn a_rebuild_keeps_the_shadow_of_copies_that_have_finished_moving() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let view = View::default();
    let shape = mesh(&Material::new(Standard::default()))?;
    let copies = scene.add(MultiMesh::new(shape.clone(), vec![copy(0., 0.)]));
    scene.set_cell(copies, cell("tile"));
    for x in [-1., 1.] {
        let spot = Some(Spot { shadow: true, angle: 42., attenuation: 1. });
        scene.add(Node::from(Light { spot, range: 12., ..Default::default() }).at(at(x, 0., 1.)));
    }
    let mut pair = Pair::new(&gpu, &scene, &view, Quality { exact: true, ..small(1) })?;
    pair.agrees(&gpu, &scene, &view, "before moving")?;
    scene.set_live_copies(copies, true);
    let Content::MultiMesh(m) = &mut scene[copies].content else { unreachable!() };
    m.instances[0] = copy(0., 0.25);
    pair.agrees(&gpu, &scene, &view, "moved")?;
    assert!(pair.kept.lamps()?.redrawn > 0);
    pair.agrees(&gpu, &scene, &view, "at rest")?;
    assert_eq!(pair.kept.lamps()?.redrawn, 0);
    let _ = scene.get_mut(copies);
    pair.agrees(&gpu, &scene, &view, "the same rows")?;
    scene.add(Node::from(shape).at(at(50., 0., 0.)));
    pair.agrees(&gpu, &scene, &view, "new node out of reach")?;
    assert_eq!(pair.kept.lamps()?.redrawn, 0);
    Ok(())
}

#[test]
fn adding_a_plain_lamp_leaves_cell_lists_in_place() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut scene = Scene::new();
    let view = View::default();
    let lamp = || Node::from(Light::default()).at(at(0., 0., -1.));
    let first = scene.add(lamp());
    let tile = scene.add(mesh(&Material::new(Standard::default()))?);
    scene.set_cell(tile, cell("one"));
    scene.add(lamp().casts(crate::LampShadow::default()));
    let mut pair = Pair::new(&gpu, &scene, &view, small(1))?;
    let before = pair.agrees(&gpu, &scene, &view, "both lamps")?;
    let count = pair.kept.rebuilds();
    scene.remove(first);
    pair.agrees(&gpu, &scene, &view, "single shadow")?;
    assert_eq!(pair.kept.rebuilds(), count);
    let fixture = scene.add(Node::default());
    scene.set_cell(fixture, cell("one"));
    let last = scene.child(fixture, lamp())?;
    scene.set_cell(last, cell("one"));
    assert!(before == pair.agrees(&gpu, &scene, &view, "lamp in cell")?);
    scene[last].visible = false;
    pair.agrees(&gpu, &scene, &view, "hidden lamp")?;
    assert_eq!(pair.kept.rebuilds(), count);
    scene[last].visible = true;
    pair.agrees(&gpu, &scene, &view, "both again")?;
    let old = pair.kept.last()?.batch.clone();
    scene.remove(fixture);
    let second = scene.add(mesh(&Material::new(Standard::default()))?);
    scene.set_cell(second, cell("one"));
    pair.agrees(&gpu, &scene, &view, "added surface")?;
    let why = Rebuild::View("cell topology");
    assert_eq!(why.detail(&old, &pair.kept.last()?.batch), format!("added {second:?}"));
    Ok(())
}
