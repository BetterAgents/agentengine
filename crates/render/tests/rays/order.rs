//! A new mesh must be complete on the GPU before a list of copies is built over it. Metal does not
//! see that dependency by itself. Large meshes, so that a missing order shows as a miss.
use super::*;
use agentengine_gpu::Frame;

const MESHES: usize = 8;

fn depth(i: usize) -> f32 {
    0.125 * (i + 1) as f32
}

// Building or copying this takes longer than starting on the next command.
fn dense(z: f32) -> Result<Mesh> {
    const N: u32 = 300;
    let mut s = Surface::default();
    for y in 0..=N {
        for x in 0..=N {
            let [u, v] = [x, y].map(|i| i as f32 / N as f32);
            s.positions.push(Vec3::new(u * 2. - 1., v * 2. - 1., z));
            s.normals.push(Vec3::new(0., 0., 1.));
            s.uv.push(Vec2::new(u, v));
        }
    }
    for y in 0..N {
        for x in 0..N {
            let a = y * (N + 1) + x;
            let [b, c, d] = [a + 1, a + N + 2, a + N + 1];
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
