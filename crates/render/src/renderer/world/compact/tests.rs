use super::*;
use crate::{Assembly, Material, Mesh, Projection, Quality, Renderer, Scene, Surface, library::Standard};

#[test]
fn a_whole_surface_halves_from_262144_triangles_to_two() -> Result<()> {
    let gpu = Gpu::headless()?;
    let mut graph = Graph::new(&gpu, 0)?;
    let quality = Quality { size: [64, 64], samples: 1, shadow_size: 64, ..Default::default() };
    let mut renderer = Renderer::new(&gpu, "no folder", quality)?;

    // Remove every other column, then every other row, retaining all four corners.
    let positions = (0..=256)
        .flat_map(|y| (0..=512).map(move |x| Vec3::new(x as f32 / 256. - 1., y as f32 / 128. - 1., -3.)))
        .collect();
    let grid = |level: u32| {
        let (dx, dy) = (1 << level.div_ceil(2), 1 << (level / 2));
        let mut indices = Vec::new();
        for y in (0..256).step_by(dy) {
            for x in (0..512).step_by(dx) {
                let (a, b) = ((y * 513 + x) as u32, ((y + dy) * 513 + x) as u32);
                indices.extend([a, b, a + dx as u32, b, b + dx as u32, a + dx as u32]);
            }
        }
        indices
    };
    let mesh = Mesh::single(Surface {
        positions,
        indices: grid(0),
        lods: (1..=17).map(|i| crate::Lod { pixels: (18 - i) as f32, indices: grid(i) }).collect(),
        material: Some(Material::new(Standard::default())),
        ..Default::default()
    })?;
    let mut scene = Scene::new();
    scene.add(Assembly::new(vec![crate::Part { mesh, instance: Default::default() }])?);
    let mut view = crate::View::default();
    renderer.load(&gpu, &scene, &view)?;
    renderer.finish_loading();
    for level in (0..=17).chain([0]) {
        view.projection = Projection::Orthographic { height: 64. / (17.5 - f64::from(level)) };
        renderer.draw(&gpu, &mut graph, &scene, &view)?.0.wait(&gpu)?;
        assert_eq!(renderer.assembly_triangles(&gpu)?, [262_144 >> level, 0, 0], "level {level}");
    }
    Ok(())
}

fn read<T: Pod>(gpu: &Gpu, buffer: &Buffer, skip: u32) -> Result<Vec<T>> {
    let offset = u64::from(skip) * size_of::<T>() as u64;
    let size = buffer.size() - offset;
    let copy = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("assembly readback"),
        size,
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, offset, &copy, 0, size);
    let bytes = gpu.map_read(&copy, gpu.submit(encoder)?)?;
    Ok(bytemuck::cast_slice(&bytes).to_vec())
}

fn copies_in_view(gpu: &Gpu, cache: &mut Option<Pipelines>, depth: &mut Depth) -> Result<(Compact, Buffer, View)> {
    let surface = Surface { positions: vec![Vec3::ZERO, Vec3::RIGHT * 0.06, Vec3::UP * 0.08], ..Default::default() };
    let part = upload_part(&gpu.device, load(&surface, false)?)?;
    let bounds = [
        [0f32, 0., -12., 0.1, 1., 0., 0., 0.],
        [0., 0., -3., 0.1, 1., 0., 0., 0.],
        [3., 0., -12., 0.1, 1., 0., 0., 0.],
        [0., 0., -12., 0.1, 3., 0., 0., 0.],
    ];
    let source = [0, 1, 2, 3].map(|i| {
        let [x, y, z, _, s, ..] = bounds[i];
        let model = [[s, 0., 0., x], [0., s, 0., y], [0., 0., s, z]];
        Instance { model, custom: [i as u32, 0], ..Default::default() }
    });
    let storage = |bytes: &[u8]| initialized(gpu, "copies", bytes, BufferUsages::STORAGE);
    let data = [storage(bytemuck::cast_slice(&source))?, storage(bytemuck::cast_slice(&bounds))?];
    let mut pose = Pose { origin: [2., 1., 0.], ..Pose::default() };
    pose.axes[0][0] = 2.;
    let table = storage(bytemuck::bytes_of(&Draw { model: pose.rows(), ..Default::default() }))?;
    let visible = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("visible copies"),
        size: size_of::<[Instance; 16]>() as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let layouts = Layouts::new(&gpu.device);
    Motion::new(gpu, cache, (&[], &Default::default(), None), &visible, &table, &layouts)?;
    let mut builder = Builder::new(depth);
    builder.add(&part, &Arc::new(vec![0, 1, 2, 3]), 0, false, 0, 0.1, 1.)?;
    let id = Scene::new().add(crate::Node::default());
    let bank = builder.finish(gpu, id, &data, None, &visible, &table, cache, &layouts)?;
    let mut view = View::new(&crate::View::default(), [256, 144]);
    view.pose.origin = pose.origin;
    view.width = 1.;
    view.height = 0.5;
    view.shift = [0.25, -0.125];
    Ok((bank, visible, view))
}

#[test]
fn only_the_camera_loses_fully_blocked_copies() -> Result<()> {
    let gpu = Gpu::headless()?;
    let (bank, visible, view) = copies_in_view(&gpu, &mut None, &mut Depth::default())?;
    let front = |d| vec![Plane { normal: [0., 0., 1.], d }];
    let casters = [front(0.), vec![Plane { normal: [1., 0., 0.], d: 4. }], front(-6.)];
    let frames = [Frame::default(); 4];
    let run = |lamps: &Lamps| -> Result<_> {
        let mut graph = Graph::new(&gpu, 0)?;
        bank.prepare(&gpu, &mut graph.compute("copies"), &view, &casters, 256, &frames, 256, lamps);
        graph.submit(&gpu)?.wait(&gpu)?;
        let draws = read::<[u32; 5]>(&gpu, &bank.indirect, 0)?;
        let instances = read::<Instance>(&gpu, &visible, 0)?;
        let slots = instances[..draws[0][1] as usize].iter().map(|i| i.custom[0]).collect::<Vec<_>>();
        Ok((draws, slots))
    };
    let made = gpu.pipelines_made();
    let spot = Lamps::default();
    let original = run(&spot)?;
    assert_eq!(original.1, [0, 1, 2, 3]);
    assert_eq!(original.0.iter().map(|d| d[1]).collect::<Vec<_>>(), [4, 4, 3, 3]);
    let mut cells = vec![5.; 256 * 144];
    bank.set_depth(&gpu, &view, Some(&cells));
    let (draws, slots) = run(&spot)?;
    assert_eq!(slots, [1]);
    assert_eq!(draws[1..], original.0[1..]);
    // The wide copy alone reaches this cell with its margin and both scales.
    cells[54 * 256 + 108] = f32::INFINITY;
    bank.set_depth(&gpu, &view, Some(&cells));
    assert_eq!(run(&spot)?.1, [1, 3]);
    cells[54 * 256 + 96] = f32::INFINITY;
    bank.set_depth(&gpu, &view, Some(&cells));
    assert_eq!(run(&spot)?.1, [0, 1, 3]);
    bank.set_depth(&gpu, &view, None);
    assert_eq!(run(&spot)?, original);

    let lamps = Lamps { balls: vec![[2., 1., 0., 4.]], focal: 128. };
    let lit = run(&lamps)?;
    assert_eq!(lit.0[3][1], 1);
    cells.fill(1.);
    bank.set_depth(&gpu, &view, Some(&cells));
    let (draws, slots) = run(&lamps)?;
    assert!(slots.is_empty());
    assert_eq!(draws[0], [3, 0, 0, 0, 0]);
    assert_eq!(draws[1..], lit.0[1..]);
    assert_eq!(run(&lamps)?, lit);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn one_upload_serves_every_assembly_and_the_piece_selector() -> Result<()> {
    use agentengine_assets::{Lod, Piece};
    use agentengine_core::Aabb;

    let gpu = Gpu::headless()?;
    let mut depth = Depth::default();
    let mut pieces = segments::Builder::new(&mut depth);
    let piece = Piece {
        bounds: Aabb::new(Vec3::new(1., 0., -13.), Vec3::splat(2.)),
        levels: vec![Lod { edge: 0., first_index: 0, indices: 3 }],
        normal_errors: vec![0.],
        parent: None,
    };
    pieces.add(&[piece], 0, 0, 0, 0., 1.)?;
    let draw = Draw { model: Pose::default().rows(), ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let pieces = pieces.finish(&gpu, Some(&segments::load(&gpu)?), &table)?.unwrap();
    let mut cache = None;
    let (first, _, view) = copies_in_view(&gpu, &mut cache, &mut depth)?;
    let (second, _, _) = copies_in_view(&gpu, &mut cache, &mut depth)?;
    let run = || -> Result<_> {
        let mut graph = Graph::new(&gpu, 0)?;
        let casters = Default::default();
        let frames = [Frame::default(); 4];
        let lamps = Lamps::default();
        {
            let mut pass = graph.compute("copies");
            for bank in [&first, &second] {
                bank.prepare(&gpu, &mut pass, &view, &casters, 256, &frames, 256, &lamps);
            }
        }
        pieces.prepare(
            &gpu,
            &mut graph.compute("pieces"),
            &view,
            &casters,
            256,
            &frames,
            256,
            &lamps,
            Default::default(),
        );
        graph.submit(&gpu)?.wait(&gpu)?;
        let count = |buffer| read::<[u32; 5]>(&gpu, buffer, 0).map(|draws| draws[0][1]);
        Ok([count(&first.indirect)?, count(&second.indirect)?, count(&pieces.indirect)?])
    };
    let cells = vec![5.; 256 * 144];
    assert_eq!(run()?, [4, 4, 1]);
    first.set_depth(&gpu, &view, Some(&cells));
    assert_eq!(run()?, [1, 1, 0]);
    first.set_depth(&gpu, &view, Some(&cells));
    first.set_depth(&gpu, &view, None);
    assert_eq!(run()?, [4, 4, 1]);
    pieces.set_depth(&gpu, &view, Some(&cells));
    assert_eq!(run()?, [1, 1, 0]);
    Ok(())
}

#[test]
fn mixed_chains_keep_slot_order_in_all_four_views_beyond_one_dispatch_row() -> Result<()> {
    let gpu = Gpu::headless()?;
    let surface = |levels: u32| {
        let surface = Surface {
            positions: vec![Vec3::ZERO, Vec3::RIGHT, Vec3::UP],
            lods: (1..levels).map(|i| crate::Lod { pixels: (levels - i) as f32, indices: vec![0, 1, 2] }).collect(),
            ..Default::default()
        };
        upload_part(&gpu.device, load(&surface, false)?)
    };
    // A single occurrence per surface is enough to cross the dispatch limit.
    const SINGLE: u32 = 65_535;
    let mut builder = Builder::default();
    let simple = surface(1)?;
    let one = Arc::new(vec![0]);
    for i in 0..SINGLE {
        builder.add(&simple, &one, 4 * i, false, 0, 0., 1.)?;
    }
    let slots = Arc::new((0..113).filter(|i| i % 9 != 0).collect::<Vec<u32>>());
    let count = slots.len() as u32;
    let mut groups = vec![];
    for (draw, levels) in [4, 33, 9].into_iter().enumerate() {
        let part = surface(levels)?;
        let output = 4 * (SINGLE + draw as u32 * count);
        let own = levels == 9;
        let commands = builder.add(&part, &slots, output, own, draw as u32, 0., 1.)?;
        groups.push((part, commands, own));
    }

    let scale = |i: u32| (i * 7 % 34) as f32 + 0.5;
    let source: Vec<_> = (0..113).map(|i| Instance { custom: [i, 0], ..Default::default() }).collect();
    let bounds: Vec<_> =
        (0..113).map(|i| [if i % 5 == 0 { 100. } else { 0. }, 0., -4., 0., scale(i), 0., 0., 0.]).collect();
    let storage = |bytes: &[u8]| initialized(&gpu, "parts", bytes, BufferUsages::STORAGE);
    let data = [storage(bytemuck::cast_slice(&source))?, storage(bytemuck::cast_slice(&bounds))?];
    let table = storage(bytemuck::cast_slice(&[Draw { model: Pose::default().rows(), ..Default::default() }; 3]))?;
    let visible = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("visible parts"),
        size: u64::from(4 * (SINGLE + 3 * count)) * size_of::<Instance>() as u64,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let layouts = Layouts::new(&gpu.device);
    let mut cache = None;
    Motion::new(&gpu, &mut cache, (&[], &Default::default(), None), &visible, &table, &layouts)?;
    let id = Scene::new().add(crate::Node::default());
    let compact = builder.finish(&gpu, id, &data, None, &visible, &table, &cache, &layouts)?;
    assert_eq!(compact.masks.size(), 4 * 32 * u64::from(SINGLE + count.div_ceil(32) * (1 + 9 + 3)));

    let view = crate::View { projection: Projection::Orthographic { height: 64. }, ..Default::default() };
    let mut frames = [Frame::default(); 4];
    frames[1].clip[1][1] = 1. / 16.;
    frames[2].clip[1][1] = 1. / 64.;
    let lamps = Lamps { focal: 3., balls: vec![[0., 0., 0., 6.]] };
    let mut graph = Graph::new(&gpu, 0)?;
    compact.prepare(
        &gpu,
        &mut graph.compute("assembly visibility"),
        &View::new(&view, [64, 64]),
        &Default::default(),
        64,
        &frames,
        64,
        &lamps,
    );
    graph.submit(&gpu)?.wait(&gpu)?;
    let draws = read::<[u32; 5]>(&gpu, &compact.indirect, 0)?;
    let visible = read::<Instance>(&gpu, &visible, 4 * SINGLE)?;
    for (view, pixels) in [1., 2., 0.5, 0.75].into_iter().enumerate() {
        // The camera and the lamp miss every fifth part. Both sun maps see all of them.
        let all = view == 1 || view == 2;
        let commands = &draws[view * compact.commands as usize..];
        assert_eq!(commands[SINGLE as usize - 1][1], u32::from(all));
        for (draw, (part, range, own)) in groups.iter().enumerate() {
            let mut start = (4 * draw + view) * count as usize;
            for (level, cmd) in range.clone().enumerate() {
                let selected = slots.iter().copied().filter(|&i| {
                    let px = scale(i) * pixels;
                    let chosen = part.lods.iter().take_while(|l| px < (1. / l.edge_length) as f32).count();
                    (all || i % 5 != 0) && chosen == level
                });
                let triangles = if level == 0 { &part.triangles } else { &part.lods[level - 1].triangles };
                let indices = if view == 0 || *own { &triangles.look } else { &triangles.shape };
                let expected: Vec<_> = selected.collect();
                let end = start + expected.len();
                let actual: Vec<_> = visible[start..end].iter().map(|item| item.custom[0]).collect();
                assert_eq!(
                    commands[cmd as usize],
                    [3, expected.len() as u32, indices.start, 0, 4 * SINGLE + start as u32]
                );
                assert_eq!(actual, expected, "view {view}, surface {draw}, level {level}");
                start = end;
            }
        }
    }
    Ok(())
}
