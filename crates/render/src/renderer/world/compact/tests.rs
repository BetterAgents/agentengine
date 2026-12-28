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
