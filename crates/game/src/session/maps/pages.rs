//! A model which reaches the game only after the first picture.
use super::*;
use crate::{glb, host::Host, picture::Shot};
use agentengine_core::Vec3;

fn wall(root: &Path) -> Result {
    let plane = glb::Grid::new(96, 64, [255, 96, 60], |u, v| Vec3::new(8. * u - 4., 5. * v, 0.));
    let file = std::fs::File::create(root.join("assets/wall.glb"))?;
    glb::write(&[plane], file)?;
    write(root, "assets.toml", "[[model]]\nfiles = ['wall.glb']\npieces = true");
    write(root, ROW, "[entities.screen]\nat = [3, 0, 0]\nmesh.model.file = 'wall.glb'");
    Ok(())
}

#[test]
fn the_first_live_view_uses_the_cooked_pieces_and_the_next_reuses_them() -> Result {
    agentengine_testkit::at_night!();
    let root = files();
    wall(root.path())?;
    let clear = "fn surface(at: Point) -> Look { var look = plain(at); look.alpha = 0.5; return look; }";
    std::fs::create_dir_all(root.path().join("shaders"))?;
    std::fs::write(root.path().join("shaders/clear.wgsl"), clear)?;
    let mut host = Host::new(Session::<Walk>::new(7, None, root.path().to_owned())?);
    let shot = Shot::new([160, 90]);
    host.take(&shot)?;
    let before = host.painter()?.gpu.pipelines_made();
    advance(&mut host.session, 3);
    let picture = host.take(&shot)?;
    let report = host.painter()?.counted()?;
    let pages = &report["stream"]["kinds"]["page"];
    assert!(pages["resident"].as_u64().is_some_and(|n| n > 0), "{report}");
    assert_eq!(pages["resident"], pages["uploaded"]);
    assert!(report["assemblies"]["triangles"].as_u64().is_some_and(|n| n > 0), "{report}");
    assert_eq!(host.painter()?.gpu.pipelines_made(), before);
    let stage = &host.composer.stage;
    let screen = host.session.world().unwrap().find("screen").unwrap();
    let inspected = stage.surfaces();
    let faces: usize =
        inspected.iter().filter(|s| stage.items[s.owner].entity == screen).map(|s| s.surface.indices.len() / 3).sum();
    assert_eq!(faces, 96 * 64 * 2);
    assert!(picture == host.take(&shot)?);
    assert_eq!(host.painter()?.drawn()["stream"]["total"]["uploaded"], 0);
    // The renderer can predate this session, for example in a prewarmed window.
    host.session.settings.piece_detail = crate::PieceDetail::Original;
    host.take(&shot)?;
    let original = host.painter()?.counted()?["assemblies"]["triangles"].as_u64().unwrap();
    assert!(original > report["assemblies"]["triangles"].as_u64().unwrap());
    host.session.settings.piece_detail = crate::PieceDetail::Shaded;
    assert!(picture == host.take(&shot)?);
    assert_eq!(host.painter()?.counted()?["assemblies"], report["assemblies"]);
    assert_eq!(host.painter()?.gpu.pipelines_made(), before);
    let paged = |stage: &crate::stage::Stage| {
        let mut active = false;
        stage.scene.visit(1, |_, node, _| {
            use agentengine_render::Content;
            active |= match &node.content {
                Content::Mesh(m) => m.is_paged(),
                Content::MultiMesh(m) => m.mesh.is_paged(),
                _ => false,
            };
        });
        active
    };
    assert!(paged(&host.composer.stage));
    host.session.state.game.map.world.with(screen, crate::Movable);
    host.take(&shot)?;
    assert!(!paged(&host.composer.stage));
    host.session.state.game.map.world.remove::<crate::Movable>(screen);
    assert!(picture == host.take(&shot)?);
    assert!(paged(&host.composer.stage));
    // What one sees through is sorted, and pages are drawn before that.
    let own = crate::Material { shader: Some("clear".into()), ..Default::default() };
    host.session.state.game.map.world.with(screen, own);
    assert!(picture != host.take(&shot)?);
    assert!(!paged(&host.composer.stage));
    Ok(())
}

agentengine_render::params! {
    struct Paint("standard_unshaded") {
        albedo: agentengine_core::Color = agentengine_core::Color::WHITE,
    }
}

#[test]
fn a_tiny_budget_can_pause_within_a_page_and_exact_views_finish_the_rest() -> Result {
    use agentengine_assets::Pieces;
    use agentengine_gpu::{Gpu, Graph};
    use agentengine_render::{DrawCell, Material, Mesh, Quality, Renderer, Scene, StreamBudget, StreamKind, View};
    let folder = files();
    let root = folder.path();
    wall(root)?;
    let path = "wall.glb";
    let out = root.join("cooked");
    let report = cook(&[Root::new("", root.join("assets"))], &out)?;
    assert!(report.faults.is_empty(), "{:?}", report.faults);
    let assets = Assets::open(&out)?;
    let directory = assets.get::<Pieces>(&Pieces::path(path))?;
    let count = directory.pages.len();
    assert!(count >= 2);
    let pages = Mesh::from_pages(&assets, path, &directory, 0..count)?;
    assert!(Mesh::from_pages(&assets, path, &directory, count..count).is_err());
    let ordinary = Mesh::single(agentengine_render::models::page_surface(&pages)?)?;
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let view = View::default();
    let settings = Quality { size: [96, 96], shadow_size: 64, ..Default::default() };
    let mut plain = Renderer::new(&gpu, "shaders", settings)?;
    let mut scene = Scene::new();
    let material = Material::new(Paint::default());
    let add = |scene: &mut Scene, mesh| {
        let node = scene.add(mesh);
        scene[node].transform.origin = Vec3::new(0., -2.5, -8.);
        scene[node].material_override = Some(material.clone());
        // Render the unmodified surface even if the coarsest version would fit this view.
        scene[node].lod_bias = 1e12;
        node
    };
    let original = add(&mut scene, ordinary);
    let (frame, direct) = plain.draw(&gpu, &mut graph, &scene, &view)?;
    frame.wait(&gpu)?;
    assert_eq!(direct.visible, 96 * 64 * 2);
    let reference = plain.read_back(&gpu)?;
    scene.remove(original);
    let node = add(&mut scene, pages);
    plain.load_pieces(&gpu)?;
    plain.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
    assert!(reference == plain.read_back(&gpu)?);
    let mut renderer = Renderer::new(&gpu, "shaders", settings)?;
    let budget = StreamBudget { per_picture: 131_075, ..Default::default() };
    renderer.load_cells(&gpu, budget)?;
    renderer.load_pieces(&gpu)?;
    scene.set_cell(node, Some(DrawCell { name: "test".into(), door: false }));
    let mut uploaded = 0;
    for _ in 0..3 {
        assert!(!renderer.stream_cells(&gpu, &scene, &[&view, &view], false)?);
        let bytes = renderer.streamed().unwrap().by_kind[&StreamKind::Page];
        assert_eq!(bytes.resident, 0);
        assert!(bytes.uploaded <= budget.per_picture);
        uploaded += bytes.uploaded;
    }
    assert!(renderer.stream_cells(&gpu, &scene, &[&view], true)?);
    let done = renderer.streamed().unwrap().by_kind[&StreamKind::Page];
    assert_eq!(done.resident, uploaded + done.uploaded);
    renderer.load(&gpu, &scene, &view)?;
    renderer.finish_loading();
    let (frame, direct) = renderer.draw(&gpu, &mut graph, &scene, &view)?;
    frame.wait(&gpu)?;
    assert!(reference == renderer.read_back(&gpu)?);
    assert_eq!(renderer.counts_with_assemblies(&gpu, direct, None)?.0.visible, 96 * 64 * 2);
    let mut wrong = (*directory).clone();
    wrong.pages[count - 1].vertices += 1;
    let broken = Mesh::from_pages(&assets, path, &wrong, 0..count)?;
    let current = std::mem::replace(&mut scene[node].content, agentengine_render::Content::Mesh(broken));
    let problem = renderer.stream_cells(&gpu, &scene, &[&view], true).unwrap_err();
    assert_eq!(problem.file, wrong.pages[count - 1].path(path));
    assert!(!problem.fix.is_empty());
    scene[node].content = current;
    assert!(renderer.stream_cells(&gpu, &scene, &[&view], true)?);
    renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
    assert!(reference == renderer.read_back(&gpu)?);

    // A short resident range of a large model. Its four packed index
    // lists take memory but never cross the host upload queue.
    let mut large = (*directory).clone();
    large.pages = directory.pages.iter().cycle().take(1024).cloned().collect();
    let joined = Mesh::from_pages(&assets, path, &large, 0..count)?;
    scene[node].content = agentengine_render::Content::Mesh(joined.clone());
    assert!(renderer.stream_cells(&gpu, &scene, &[&view], true)?);
    let bytes = renderer.streamed().unwrap().by_kind[&StreamKind::Page];
    assert_eq!(bytes.uploaded, done.resident);
    assert!(bytes.resident >= 2 * done.resident + 4 * 4 * 3 * 96 * 64 * 2);
    renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
    assert!(reference == renderer.read_back(&gpu)?);
    // A second copy has its own transform and must not replace the first
    // copy's selection with its empty list.
    let other = add(&mut scene, joined);
    scene[other].transform.origin.x += 100.;
    scene.set_cell(other, Some(DrawCell { name: "test".into(), door: false }));
    assert!(renderer.stream_cells(&gpu, &scene, &[&view], true)?);
    assert_eq!(renderer.streamed().unwrap().by_kind[&StreamKind::Page].uploaded, 0);
    renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
    assert!(reference == renderer.read_back(&gpu)?);
    Ok(())
}
