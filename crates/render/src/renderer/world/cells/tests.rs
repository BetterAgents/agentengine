use super::*;
use crate::{CellDetail, DistantBlock, DistantLevel, Instance, MultiMesh, Projection, Surface, Visibility};
use agentengine_core::Vec3;

fn triangle() -> Result<Mesh> {
    Mesh::single(Surface { positions: vec![Vec3::ZERO, Vec3::RIGHT, Vec3::UP], ..Surface::default() })
}

fn cell(name: &str) -> Option<DrawCell> {
    Some(DrawCell { name: name.into(), door: false })
}

struct Pictures {
    gpu: Gpu,
    pages: Pages,
    textures: Textures,
    cells: Cells,
}

impl Pictures {
    fn new(resident: u64) -> Result<Self> {
        Ok(Self {
            gpu: Gpu::headless()?,
            pages: Pages::default(),
            textures: Textures::default(),
            cells: Cells::new(StreamBudget { per_picture: 16, resident, margin: 0 })?,
        })
    }

    fn draw(&mut self, scene: &Scene, views: &[&View], exact: bool, pins: &[r::Key]) -> Result<()> {
        self.cells.picture(
            &self.gpu,
            (&mut self.pages, &mut self.textures),
            scene,
            (views, [64; 2]),
            exact,
            pins.iter().copied(),
        )?;
        let report = &self.cells.report;
        let totals = self.cells.queue.totals();
        assert_eq!(report.all, totals.all);
        assert_eq!(report.by_kind, totals.by_kind);
        assert_eq!(report.cached, totals.by_cell.get(&None).copied().unwrap_or_default());
        assert_eq!(report.by_cell.len(), totals.by_cell.keys().flatten().count());
        for (name, &owner) in &self.cells.names {
            assert_eq!(report.by_cell.get(name), totals.by_cell.get(&Some(owner)));
        }
        assert_eq!(report.pending, self.cells.frame.pending);
        assert_eq!((report.lists, report.reused), (0, 0));
        Ok(())
    }
}

#[test]
fn identical_local_rows_share_one_allocation_while_each_node_moves_and_leaves() -> Result<()> {
    let mut p = Pictures::new(2048)?;
    let mut scene = Scene::new();
    let mesh = triangle()?;
    let patch = Instance { custom: [1., 2., 0., 0.], ..Instance::default() };
    let mut moved = patch;
    moved.transform.origin.x = 2.;
    let tint = Instance { color: agentengine_core::Color::RED, ..patch };
    let other = Instance { custom: [2., 1., 0., 0.], ..patch };
    let [a, b, c, d, e] = [patch, patch, moved, tint, other].map(|item| {
        let id = scene.add(MultiMesh::new(mesh.clone(), vec![item]));
        scene.set_cell(id, cell("right"));
        id
    });
    scene.set_cell(a, cell("left"));
    scene[b].transform.origin.x = 8.;
    let views = [&View::default()];
    p.draw(&scene, &views, true, &[])?;
    let first = p.cells.frame.clone();
    let rows = &first.rows;
    assert_eq!(p.cells.report.by_kind[&r::Kind::MultiMesh].uploaded, 4 * 80);
    assert!(Arc::ptr_eq(&rows[&a].1, &rows[&b].1));
    for id in [c, d, e] {
        assert!(!Arc::ptr_eq(&rows[&a].1, &rows[&id].1));
    }
    scene.remove(a);
    p.draw(&scene, &views, true, &[])?;
    assert_eq!(p.cells.report.all.uploaded, 0);
    assert_eq!(p.cells.report.cached.resident, 0);
    assert!(Arc::ptr_eq(&rows[&a].1, &p.cells.frame.rows[&b].1));
    let Content::MultiMesh(copies) = &mut scene[b].content else { unreachable!() };
    copies.instances[0] = other;
    p.draw(&scene, &views, true, &[])?;
    assert_eq!(p.cells.report.cached.resident, 80);
    assert!(Arc::ptr_eq(&rows[&e].1, &p.cells.frame.rows[&b].1));
    Ok(())
}

#[test]
fn resident_rows_are_shared_but_all_current_views_choose_the_coverage() -> Result<()> {
    let mut p = Pictures::new(256)?;
    let mut scene = Scene::new();
    let mesh = triangle()?;
    let near = scene.add(MultiMesh::new(mesh.clone(), vec![Instance::default()]));
    let far = scene.add(mesh.clone());
    let block = scene.add(mesh);
    for (id, name) in [(near, "near"), (far, "far"), (block, "block")] {
        scene.set_cell(id, cell(name));
    }
    let level = |name: &str, error| DistantLevel { name: name.into(), corner: [0.; 2], side: 1., error };
    scene.set_distant(vec![DistantBlock {
        far: level("block", 0.1),
        cells: vec![CellDetail { near: "near".into(), live: true, far: level("far", 0.9 / 64.) }],
    }]);
    let lens = |height| View { projection: Projection::Orthographic { height }, ..View::default() };
    let (overlap, wide) = (lens(1.), lens(1.25));
    let mut moving = View::default();
    p.draw(&scene, &[&moving], true, &[])?;
    let first = p.cells.frame.clone();
    assert_eq!(p.cells.report.by_cell["near"].uploaded, 224);
    p.draw(&scene, &[&wide, &overlap], false, &first.keys)?;
    let middle = p.cells.frame.clone();
    assert!(Arc::ptr_eq(&first.rows, &middle.rows));
    assert_eq!(middle.coverage[&near].count_ones(), 8);
    assert_eq!(middle.coverage[&near], !middle.coverage[&far]);
    assert_eq!(p.cells.report.coverage["far"], 8);
    assert_eq!(p.cells.report.all.uploaded, 0);
    p.cells.report.lists = 1;
    p.cells.report.reused = 2;
    p.draw(&scene, &[&wide], true, &[])?;
    assert_eq!(p.cells.report.coverage, BTreeMap::from([("far".into(), 16)]));
    assert!(p.cells.frame.hidden.contains("near"));
    assert!(p.cells.frame.coverage.is_empty());
    moving.camera.origin[0] = -100.;
    p.draw(&scene, &[&moving], true, &[])?;
    assert_eq!(p.cells.report.coverage, BTreeMap::from([("block".into(), 16)]));
    moving.camera.origin[0] = 0.;
    p.draw(&scene, &[&wide, &moving], true, &[])?;
    assert_eq!(p.cells.report.coverage, BTreeMap::from([("near".into(), 16)]));
    assert!(Arc::ptr_eq(&first.keys, &p.cells.frame.keys));
    assert_eq!(first.hidden, p.cells.frame.hidden);
    assert_eq!(middle.coverage.len(), 2);
    Ok(())
}

crate::params! { struct Paint("paint") {
    eye: f32 = 0., maps: [[Texture; 2]; 1] = [[white, black]],
}}

#[test]
fn a_shared_pass_only_needs_new_uploads_when_its_images_change() -> Result<()> {
    let mut p = Pictures::new(512)?;
    let mut scene = Scene::new();
    let paint =
        Material::new(Paint { maps: [[Texture::rgba8(2, 2, vec![1; 16])?, Texture::White]], ..Paint::default() });
    let mut first = Material::new(Paint::default());
    first.next_pass = Some(Arc::new(paint.clone()));
    let mesh = triangle()?;
    for name in ["one", "two"] {
        let id = scene.add(Node::from(mesh.clone()).material(first.clone()));
        scene.set_cell(id, cell(name));
    }
    let views = [&View::default()];
    p.draw(&scene, &views, true, &[])?;
    let ready = p.cells.frame.clone();
    paint.edit::<Paint>(|v| v.eye = 3.)?;
    p.draw(&scene, &views, false, &[])?;
    assert!(Arc::ptr_eq(&ready.keys, &p.cells.frame.keys));
    let replacement = Texture::rgba8(4, 4, vec![2; 64])?;
    paint.edit::<Paint>(|v| v.maps[0][0] = replacement)?;
    for left in [48, 32] {
        p.draw(&scene, &views, false, &ready.keys)?;
        assert_eq!(p.cells.frame.waiting, HashSet::from(["one".into(), "two".into()]));
        assert_eq!(p.cells.report.pending, 1);
        assert_eq!(p.cells.report.cached.resident, 16);
        assert_eq!(p.cells.report.by_cell["one"].queued, left);
        assert_eq!(p.cells.report.all.staging, 64);
    }
    p.draw(&scene, &views, true, &[])?;
    assert_eq!(p.cells.report.by_cell["one"].uploaded, 32);
    assert_eq!(p.cells.report.by_cell["one"].resident, 208);
    assert!(p.cells.frame.waiting.is_empty());
    assert!(p.cells.retained(&ready));
    // Even the very same pixels must still pass mip level validation after an edit.
    let Texture::Image(pixels) = paint.get::<Paint>().unwrap().maps[0][0].clone() else { unreachable!() };
    paint.edit::<Paint>(|v| v.maps[0][0] = Texture::Mipmapped(pixels.clone(), 2))?;
    assert!(p.draw(&scene, &views, true, &[]).unwrap_err().to_string().contains("Invalid"));
    paint.edit::<Paint>(|v| v.maps[0][0] = Texture::Image(pixels))?;
    p.draw(&scene, &views, true, &[])?;
    assert_eq!(p.cells.report.all.uploaded, 0);
    Ok(())
}

#[test]
fn the_first_new_uploads_use_doors_then_the_current_camera_on_each_layer() -> Result<()> {
    let mut p = Pictures::new(256)?;
    let mut scene = Scene::new();
    let mesh = triangle()?;
    let mut paints = Vec::new();
    for (name, x, layers, door) in [("left", 0., 1, false), ("right", 20., 1, false), ("door", 60., 2, true)] {
        let paint = Material::new(Paint::default());
        let id = scene.add(Node::from(mesh.clone()).material(paint.clone()));
        scene[id].transform.origin.x = x;
        scene[id].layers = layers;
        scene.set_cell(id, Some(DrawCell { name: name.into(), door }));
        paints.push(paint);
    }
    let mut main = View { layers: 1, ..View::default() };
    let other = View { layers: 2, ..View::default() };
    p.draw(&scene, &[&main, &other], true, &[])?;
    p.draw(&scene, &[&main, &other], false, &[])?;
    for paint in paints {
        let image = Texture::rgba8(2, 2, vec![1; 16])?;
        paint.edit::<Paint>(|v| v.maps[0][1] = image)?;
    }
    p.draw(&scene, &[&main, &other], false, &[])?;
    assert_eq!(p.cells.report.by_cell["door"].uploaded, 16);
    main.camera.origin[0] = 18.;
    p.draw(&scene, &[&other, &main], false, &[])?;
    assert_eq!(p.cells.report.by_cell["right"].uploaded, 16);
    assert_eq!(p.cells.frame.waiting, HashSet::from(["left".into()]));
    p.draw(&scene, &[&main, &other], true, &[])?;
    assert_eq!(p.cells.report.by_cell["left"].uploaded, 16);
    Ok(())
}

#[test]
fn a_parent_edit_can_change_membership_without_changing_any_cell_node() -> Result<()> {
    let mut p = Pictures::new(512)?;
    let mut scene = Scene::new();
    let parent = scene.add(Node::default());
    let child = scene.child(parent, triangle()?)?;
    let other = scene.add(Node { layers: 2, ..Node::from(triangle()?) });
    scene.set_cell(child, cell("child"));
    scene.set_cell(other, cell("other"));
    let a = View { layers: 1, ..View::default() };
    let b = View { layers: 2, ..View::default() };
    p.draw(&scene, &[&a], true, &[])?;
    let first = p.cells.frame.clone();
    scene[parent].transform.origin.x = 8.;
    p.draw(&scene, &[&a], true, &[])?;
    assert_eq!(p.cells.frame.stamp, scene.stamp());
    assert!(Arc::ptr_eq(&first.keys, &p.cells.frame.keys));
    scene[parent].visible = false;
    p.draw(&scene, &[&a], true, &[])?;
    assert!(p.cells.frame.keys.is_empty());
    assert_eq!(p.cells.report.cached.resident, 144);
    scene[parent].visible = true;
    p.draw(&scene, &[&a], true, &[])?;
    assert_eq!(p.cells.report.by_cell["child"].resident, 144);
    p.draw(&scene, &[&a, &b], true, &[])?;
    assert_eq!(p.cells.report.by_cell["other"].uploaded, 144);
    scene[child].range = Some(Visibility::NEVER);
    p.draw(&scene, &[&a, &b], true, &[])?;
    assert!(!p.cells.report.by_cell.contains_key("child"));
    assert_eq!(p.cells.frame.layers, 3);
    Ok(())
}

#[test]
fn a_failed_exact_picture_cannot_reuse_stale_claims_when_the_old_scene_returns() -> Result<()> {
    let mut p = Pictures::new(144)?;
    let mut scene = Scene::new();
    let a = scene.add(triangle()?);
    scene.set_cell(a, cell("a"));
    let mut other = Scene::new();
    let b = other.add(triangle()?);
    other.set_cell(b, cell("b"));
    let views = [&View::default()];
    p.draw(&scene, &views, true, &[])?;
    let held = p.cells.frame.clone();
    assert!(p.draw(&other, &views, true, &held.keys).is_err());
    assert!(p.cells.retained(&held));
    p.draw(&scene, &views, true, &[])?;
    assert_eq!(p.cells.report.by_cell["a"].resident, 144);
    assert_eq!(p.cells.report.all.uploaded, 0);
    assert!(!p.cells.nodes.contains_key(&b));
    p.draw(&other, &views, true, &[])?;
    assert!(!p.cells.retained(&held));
    Ok(())
}

/// The failed picture forgets its nodes, so nothing says any more that the copies of the last one have left.
#[test]
fn copies_do_not_outlive_a_failed_picture() -> Result<()> {
    let mut p = Pictures::new(224)?;
    let mut scene = Scene::new();
    let a = scene.add(MultiMesh::new(triangle()?, vec![Instance::default()]));
    scene.set_cell(a, cell("a"));
    let mut other = Scene::new();
    let b = other.add(triangle()?);
    other.set_cell(b, cell("b"));
    let views = [&View::default()];
    p.draw(&scene, &views, true, &[])?;
    let held = p.cells.frame.clone();
    assert!(held.rows.contains_key(&a));
    assert!(p.draw(&other, &views, true, &held.keys).is_err());
    p.draw(&other, &views, true, &[])?;
    assert!(p.cells.frame.rows.is_empty());
    Ok(())
}

#[test]
fn resident_pictures_renew_both_active_and_pinned_allocations_before_pressure() -> Result<()> {
    let mut p = Pictures::new(288)?;
    for pin_again in [true, false] {
        let mut scene = Scene::new();
        let views = [&View::default()];
        let a = scene.add(triangle()?);
        let b = scene.add(triangle()?);
        scene.set_cell(a, cell("a"));
        scene.set_cell(b, cell("b"));
        p.draw(&scene, &views, true, &[])?;
        let (first, second) = (p.cells.nodes[&a].keys[0], p.cells.nodes[&b].keys[0]);
        scene[b].visible = false;
        p.draw(&scene, &views, true, &[])?;
        p.draw(&scene, &views, true, &[second])?;
        p.draw(&scene, &views, true, if pin_again { std::slice::from_ref(&second) } else { &[] })?;
        // A tie evicts the first allocation. Otherwise the unpinned one is older.
        scene[a].content = Content::Mesh(triangle()?);
        p.draw(&scene, &views, true, &[])?;
        assert_eq!(p.cells.table.entries.contains_key(&first), !pin_again);
        assert_eq!(p.cells.table.entries.contains_key(&second), pin_again);
    }
    Ok(())
}

/// What the rays at the probes see of a list that has just been made.
fn probed(p: &Pictures, scene: &Scene, view: &View) -> Vec<NodeId> {
    let stream = super::super::Stream { cells: Some(p.cells.frame.clone()), ..Default::default() };
    let batch = Batch::new(scene, view, &stream, Default::default(), None);
    let input = super::super::super::probes::Input { scene, visible: batch.probe_input.as_deref() };
    let mut seen = Vec::new();
    input.visit(2, |id, _, _| seen.push(id));
    seen
}

fn with_probe_rays() -> View {
    let mut view = View { layers: 1, projection: Projection::Orthographic { height: 1.25 }, ..View::default() };
    view.environment.probes = Some(Arc::new(crate::Probes { layers: 2, ..Default::default() }));
    view.environment.rays = Some(crate::Rays { probes: true, ..Default::default() });
    view
}

#[test]
fn probes_see_a_lamp_unless_its_cell_waits_or_is_hidden() -> Result<()> {
    let mut p = Pictures::new(1024)?;
    let mut scene = Scene::new();
    let view = with_probe_rays();
    let lamp = scene.add(Node { layers: 3, ..Node::from(crate::Light::default()) });
    p.draw(&scene, &[&view], true, &[])?;
    assert_eq!(probed(&p, &scene, &view), [lamp]);
    scene.set_cell(lamp, cell("near"));
    p.draw(&scene, &[&view], true, &[])?;
    assert_eq!(probed(&p, &scene, &view), [lamp], "a cell with nothing else");
    for name in ["near", "far", "block"] {
        let id = scene.add(triangle()?);
        scene.set_cell(id, cell(name));
    }
    p.draw(&scene, &[&view], false, &[])?;
    assert!(p.cells.frame.waiting.contains("near"));
    assert_eq!(probed(&p, &scene, &view), []);
    p.draw(&scene, &[&view], true, &[])?;
    assert_eq!(probed(&p, &scene, &view), [lamp]);
    let level = |name: &str, error| DistantLevel { name: name.into(), corner: [0.; 2], side: 1., error };
    scene.set_distant(vec![DistantBlock {
        far: level("block", 0.1),
        cells: vec![CellDetail { near: "near".into(), live: true, far: level("far", 0.9 / 64.) }],
    }]);
    p.draw(&scene, &[&view], true, &[])?;
    assert!(p.cells.frame.hidden.contains("near"));
    assert_eq!(probed(&p, &scene, &view), []);
    Ok(())
}

#[test]
fn probes_leave_out_a_hidden_node_though_the_rest_of_its_cell_is_drawn() -> Result<()> {
    let mut p = Pictures::new(1024)?;
    let mut scene = Scene::new();
    let view = with_probe_rays();
    let mut add = || -> Result<_> {
        let drawn = scene.add(triangle()?);
        scene.set_cell(drawn, cell("hall"));
        let copy = scene.add(Node { layers: 2, ..Node::from(triangle()?) });
        scene.set_probe_owner(copy, Some(drawn));
        Ok((drawn, copy))
    };
    let ((first, a), (_, b)) = (add()?, add()?);
    p.draw(&scene, &[&view], true, &[])?;
    assert_eq!(probed(&p, &scene, &view), [a, b]);
    scene[first].visible = false;
    p.draw(&scene, &[&view], true, &[])?;
    assert_eq!(probed(&p, &scene, &view), [b]);
    Ok(())
}
