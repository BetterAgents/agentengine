//! A new mesh must be complete on the GPU before a list of copies is built over it. Metal does not
//! see that dependency by itself. Large meshes, so that a missing order shows as a miss.
use super::*;
use agentengine_gpu::{Frame, wgpu::PollType};

const MESHES: usize = 8;

fn depth(i: usize) -> f32 {
    0.125 * (i + 1) as f32
}

// Building or copying this takes longer than starting on the next command.
fn dense(z: f32) -> Result<Mesh> {
    sheet(z, 300)
}

fn sheet(z: f32, n: u32) -> Result<Mesh> {
    let mut s = Surface::default();
    for y in 0..=n {
        for x in 0..=n {
            let [u, v] = [x, y].map(|i| i as f32 / n as f32);
            s.positions.push(Vec3::new(u * 2. - 1., v * 2. - 1., z));
            s.normals.push(Vec3::new(0., 0., 1.));
            s.uv.push(Vec2::new(u, v));
        }
    }
    for y in 0..n {
        for x in 0..n {
            let a = y * (n + 1) + x;
            let [b, c, d] = [a + 1, a + n + 2, a + n + 1];
            s.indices.extend([a, c, b, a, d, c]);
        }
    }
    Mesh::single(s)
}

fn wall(i: usize) -> Result<Node> {
    Ok(Node::from(dense(-depth(i))?).material(paint()).at(at(0., -2.)))
}

// Not sealed for play, where a large mesh first waits for a worker.
fn stage<'a>(gpu: &'a Gpu, scene: &Scene, view: &View) -> Result<Stage<'a>> {
    let mut r = renderer(gpu, 1)?;
    r.load(gpu, scene, view)?;
    let queries = Queries::new(gpu, &r)?;
    Ok(Stage { gpu, graph: Graph::new(gpu, 0)?, r, queries, pipelines: gpu.pipelines_made() })
}

struct Asked(agentengine_gpu::wgpu::Buffer);

fn record(stage: &mut Stage, scene: &Scene, view: &View) -> Result<Asked> {
    stage.r.record(stage.gpu, &mut stage.graph, scene, view)?;
    assert_eq!(stage.report().fault, None);
    Ok(Asked(stage.queries.record(stage.gpu, &mut stage.graph, &stage.r, &[forward(0., 10.)])?))
}

fn hit(gpu: &Gpu, asked: &Asked, frame: &Frame, i: usize) -> Result<bool> {
    let hit = query::read(gpu, &asked.0, frame.index.clone())?[0];
    Ok((hit.normal_distance[3] - 2. - depth(i)).abs() < 0.001)
}

fn none_missed(missed: &[usize], of: usize) {
    assert!(missed.is_empty(), "rays missed {} of {of}: {missed:?}", missed.len());
}

#[test]
fn a_mesh_stays_visible_while_its_compact_copy_replaces_it() -> Result<()> {
    agentengine_testkit::at_night!();
    let Some(gpu) = device()? else { return Ok(()) };
    let view = view();
    let mut scene = Scene::new();
    let id = scene.add(wall(MESHES)?);
    let mut stage = stage(&gpu, &scene, &view)?;
    let mut missed = vec![];
    for i in 0..MESHES {
        scene[id] = wall(i)?;
        for picture in 0..5 {
            let asked = record(&mut stage, &scene, &view)?;
            assert_eq!(stage.report().built, usize::from(picture == 0));
            let frame = stage.graph.submit(&gpu)?;
            if !hit(&gpu, &asked, &frame, i)? {
                missed.push(10 * i + picture);
            }
        }
        assert_eq!(stage.report().compacted, 1);
    }
    none_missed(&missed, 5 * MESHES);
    Ok(())
}

#[test]
fn a_second_view_in_the_recording_sees_the_mesh_that_the_first_builds() -> Result<()> {
    agentengine_testkit::at_night!();
    let Some(gpu) = device()? else { return Ok(()) };
    let view = view();
    let mut scene = Scene::new();
    let id = scene.add(wall(MESHES)?);
    let mut stage = stage(&gpu, &scene, &view)?;
    let mut missed = vec![];
    for i in 0..MESHES {
        scene[id] = wall(i)?;
        record(&mut stage, &scene, &view)?;
        assert_eq!(stage.report().built, 1);
        let asked = record(&mut stage, &scene, &view)?;
        assert_eq!(stage.report().built, 0);
        let frame = stage.graph.submit(&gpu)?;
        if !hit(&gpu, &asked, &frame, i)? {
            missed.push(i);
        }
    }
    none_missed(&missed, MESHES);
    Ok(())
}

// Enough at once to keep the card busy until the next picture is there.
const CROWD: usize = 6;
const ROUNDS: usize = 2;

fn crowd(z: f32) -> Result<(Scene, Mesh)> {
    let mut scene = Scene::new();
    let meshes = (0..CROWD).map(|_| dense(z)).collect::<Result<Vec<_>>>()?;
    for (i, mesh) in meshes.iter().enumerate() {
        scene.add(Node::from(mesh.clone()).material(paint()).at(at(3. * i as f32, -2.)));
    }
    Ok((scene, meshes[0].clone()))
}

#[test]
fn the_next_picture_sees_meshes_that_the_card_still_builds() -> Result<()> {
    agentengine_testkit::at_night!();
    let Some(gpu) = device()? else { return Ok(()) };
    let view = view();
    let mut stage = stage(&gpu, &crowd(0.)?.0, &view)?;
    let mut missed = vec![];
    for round in 0..ROUNDS {
        let (mut scene, mesh) = crowd(-depth(round))?;
        stage.r.record(&gpu, &mut stage.graph, &scene, &view)?;
        assert_eq!(stage.report().built, CROWD);
        stage.graph.submit(&gpu)?;
        // More copies than the list of the last picture holds. If that list were used again,
        // the card would finish the last picture first, and with it the meshes.
        for i in 0..CROWD {
            scene.add(Node::from(mesh.clone()).material(paint()).at(at(-3. * (i + 1) as f32, -2.)));
        }
        let rays: Vec<_> = (0..CROWD).map(|i| forward(3. * i as f32, 10.)).collect();
        let hits = stage.ask(&scene, &view, &rays)?;
        let report = stage.report();
        assert_eq!((report.built, report.meshes, report.instances), (0, CROWD, 2 * CROWD), "{report:?}");
        for (i, hit) in hits.iter().enumerate() {
            if (hit.normal_distance[3] - 2. - depth(round)).abs() > 0.001 {
                missed.push(10 * round + i);
            }
        }
    }
    none_missed(&missed, CROWD * ROUNDS);
    Ok(())
}

// About a second after the last use the card lets go of a mesh, and a build does not ask for it again by itself.
// One pause for all cases. Each has its own meshes, because rays bring back those that they use.
#[test]
fn rays_still_hit_every_mesh_after_a_pause_without_pictures() -> Result<()> {
    agentengine_testkit::at_night!();
    let Some(gpu) = device()? else { return Ok(()) };
    let view = view();
    // The smallest meshes stay within reach on their own.
    let node =
        |i: usize, n| -> Result<Node> { Ok(Node::from(sheet(-0.5, n)?).material(paint()).at(at(3. * i as f32, -2.))) };
    let rays: Vec<_> = (0..MESHES).map(|i| forward(3. * i as f32, 10.)).collect();
    let mut missed = vec![];
    let mut check = |case: usize, hits: Vec<Ray>| {
        let far = |hit: &Ray| (hit.normal_distance[3] - 2.5).abs() > 0.001;
        missed.extend(hits.iter().enumerate().filter(|(_, hit)| far(hit)).map(|(i, _)| 10 * case + i));
    };
    let wait = |index| {
        gpu.device.poll(PollType::Wait { submission_index: Some(index), timeout: None }).unwrap();
    };
    let mut cases = vec![];
    for _ in 0..3 {
        let mut scene = Scene::new();
        let ids = (0..MESHES).map(|i| Ok(scene.add(node(i, 20 + 5 * i as u32)?))).collect::<Result<Vec<_>>>()?;
        let mut stage = stage(&gpu, &scene, &view)?;
        // Making a compact copy brings its mesh back too, so let that end first.
        for _ in 0..5 {
            stage.r.record(&gpu, &mut stage.graph, &scene, &view)?;
            wait(stage.graph.submit(&gpu)?.index);
        }
        assert_eq!(stage.report().compacted, MESHES);
        cases.push((stage, scene, ids[0]));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));
    // Only rays, then a build of old meshes, then one with a new mesh among them.
    for (case, (stage, scene, first)) in (1..).zip(&mut cases) {
        stage.pipelines = gpu.pipelines_made();
        if case == 3 {
            scene[*first] = node(0, 60)?;
        }
        if case > 1 {
            stage.r.record(&gpu, &mut stage.graph, scene, &view)?;
            assert_eq!((stage.report().built, stage.report().meshes), (usize::from(case == 3), MESHES));
            // Rays that already wait on the card would bring the meshes along for the build.
            wait(stage.graph.submit(&gpu)?.index);
        }
        let read = stage.queries.record(&gpu, &mut stage.graph, &stage.r, &rays)?;
        let index = stage.graph.submit(&gpu)?.index;
        check(case, query::read(&gpu, &read, index)?);
        check(10 + case, stage.ask(scene, &view, &rays)?);
    }
    none_missed(&missed, 6 * MESHES);
    Ok(())
}
