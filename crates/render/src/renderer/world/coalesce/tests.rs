use super::*;

fn read(gpu: &Gpu, joined: &Joined, select: impl FnOnce(&mut ComputePass)) -> Result<([[u32; 5]; 4], Vec<u32>)> {
    let size = joined.indirect.size();
    let copy = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("joined pieces readback"),
        size: size + joined.indices.size(),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        select(&mut pass);
        joined.prepare(&mut pass);
    }
    encoder.copy_buffer_to_buffer(&joined.indirect, 0, &copy, 0, size);
    encoder.copy_buffer_to_buffer(&joined.indices, 0, &copy, size, joined.indices.size());
    let bytes = gpu.map_read(&copy, gpu.submit(encoder)?)?;
    let (draws, indices) = bytes.split_at(size as usize);
    Ok((bytemuck::pod_read_unaligned(draws), bytemuck::cast_slice(indices).to_vec()))
}

#[test]
fn selected_ranges_rebase_into_four_independent_draws() -> Result<()> {
    let gpu = Gpu::headless()?;
    let programs = load(&gpu)?;
    let made = gpu.pipelines_made();
    // Start beyond one storage alignment, partway into the next. Two coarse levels follow the originals.
    let mut words = vec![u32::MAX; 259];
    words.extend([2, 0, 1, 1, 3, 2, 0, 2, 1, 12, 13, 14, 14, 15, 12, 2, 3, 1, 15, 13, 12]);
    let geometry = initialized(&gpu, "geometry", bytemuck::cast_slice(&words), BufferUsages::STORAGE)?;
    let other = [3, 1, 0, 0, 87];
    let a = [6, 1, 0, 100, 42];
    let b = [3, 1, 6, 7, 42];
    let c = [6, 1, 9, (-3i32) as u32, 42];
    let hidden = |mut cmd: [u32; 5]| {
        cmd[1] = 0;
        cmd
    };
    let mut lists = [
        [other, a, b, c, other],
        [other, hidden(a), b, [3, 1, 18, c[3], 42], other],
        [other, hidden(a), hidden(b), hidden(c), other],
        [other, [3, 1, 15, 100, 42], hidden(b), c, other],
    ];
    let commands =
        initialized(&gpu, "commands", bytemuck::cast_slice(&lists), BufferUsages::STORAGE | BufferUsages::COPY_DST)?;
    let input =
        Input { commands: &commands, stride: 5, range: 1..4, geometry: &geometry, index_word: 259, capacity: 15 };
    let joined = Joined::new(&gpu, &programs, input)?;
    assert_eq!(joined.indirect.size(), 4 * 20);
    assert!(joined.indirect.usage().contains(BufferUsages::INDIRECT));
    assert_eq!(joined.indices.size(), 4 * 15 * 4);
    assert!(joined.indices.usage().contains(BufferUsages::INDEX));
    let (draws, indices) = read(&gpu, &joined, |_| {})?;
    assert_eq!(draws, [[15, 1, 0, 0, 42], [6, 1, 15, 0, 42], [0, 0, 30, 0, 42], [9, 1, 45, 0, 42]]);
    assert_eq!(&indices[..15], &[102, 100, 101, 101, 103, 102, 7, 9, 8, 9, 10, 11, 11, 12, 9]);
    assert_eq!(&indices[15..21], &[7, 9, 8, 12, 10, 9]);
    assert_eq!(&indices[45..54], &[102, 103, 101, 9, 10, 11, 11, 12, 9]);

    // The old lists are completely hidden. A different draw row now fills the previously empty view.
    for (view, list) in lists.iter_mut().enumerate() {
        for cmd in &mut list[1..4] {
            cmd[1] = u32::from(view == 2);
            cmd[4] = 11;
        }
    }
    gpu.queue.write_buffer(&commands, 0, bytemuck::cast_slice(&lists));
    let (draws, next) = read(&gpu, &joined, |_| {})?;
    assert_eq!(draws, [[0, 0, 0, 0, 11], [0, 0, 15, 0, 11], [15, 1, 30, 0, 11], [0, 0, 45, 0, 11]]);
    assert_eq!(&next[30..45], &indices[..15]);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn stable_order_across_blocks_and_dispatch_rows() -> Result<()> {
    let gpu = Gpu::headless()?;
    // A partial row of scatter groups, a partial block, and more block totals than lanes.
    let count = 65_537u32;
    let mut lists = vec![[0u32; 5]; (count * VIEWS) as usize];
    let mut words = Vec::new();
    let mut expected = [const { Vec::new() }; 4];
    for i in 0..count {
        let n = match i {
            0 => 9_000,
            127 | 128 | 65_535 => 387,
            _ => 3 * (i % 3 + 1),
        };
        let first = words.len() as u32;
        let base = 10_000 * i;
        words.extend((0..n).map(|j| (i + 5 * j) % n));
        let visible = [true, i % 5 != 0, i == 128 || i == count - 1, false];
        for (view, show) in visible.into_iter().enumerate() {
            lists[view * count as usize + i as usize] = [n, u32::from(show), first, base, 29];
            if show {
                expected[view].extend(words[first as usize..].iter().map(|v| v + base));
            }
        }
    }
    let commands = initialized(&gpu, "commands", bytemuck::cast_slice(&lists), BufferUsages::STORAGE)?;
    let geometry = initialized(&gpu, "geometry", bytemuck::cast_slice(&words), BufferUsages::STORAGE)?;
    let capacity = words.len() as u32;
    let input =
        Input { commands: &commands, stride: count, range: 0..count, geometry: &geometry, index_word: 0, capacity };
    let mut joined = Joined::new(&gpu, &load(&gpu)?, input)?;
    assert_eq!(joined.scatter, [32_769, 2]);
    // Exercise the scan's row and tail guards too, without allocating millions of commands.
    joined.scan = grid(count.div_ceil(LANES), 32)?;
    let (draws, indices) = read(&gpu, &joined, |_| {})?;
    for (view, list) in expected.iter().enumerate() {
        let start = view as u32 * capacity;
        assert_eq!(draws[view], [list.len() as u32, u32::from(!list.is_empty()), start, 0, 29]);
        for (i, &index) in list.iter().enumerate() {
            assert_eq!(indices[start as usize + i], index, "view {view}, index {i}");
        }
    }
    Ok(())
}

#[test]
fn selection_and_join_share_one_pass() -> Result<()> {
    use super::super::{Draw, Frame, View, segments};
    use crate::pose::Pose;
    use agentengine_assets::{Lod, Piece};
    use agentengine_core::{Aabb, Vec3};

    let gpu = Gpu::headless()?;
    let programs = load(&gpu)?;
    let draw = Draw { model: Pose::default().rows(), first_instance: 16, ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let piece = [Piece {
        bounds: Aabb::new(Vec3::new(-1., -1., -11.), Vec3::splat(2.)),
        levels: vec![Lod { edge: 0., first_index: 0, indices: 6 }, Lod { edge: 0.01, first_index: 6, indices: 3 }],
        normal_errors: vec![0.; 2],
        parent: None,
    }];
    let mut builder = segments::Builder::default();
    let mut words = Vec::new();
    for i in 0..=LANES {
        builder.add(&piece, i * 9, i as i32 * 4, 0, 0., 1.)?;
        words.extend([0u32, 1, 2, 2, 3, 0, 1, 3, 0]);
    }
    let geometry = initialized(&gpu, "geometry", bytemuck::cast_slice(&words), BufferUsages::STORAGE)?;
    let selected = builder.finish(&gpu, Some(&segments::load(&gpu)?), &table)?.unwrap();
    let view = View::new(&crate::View::default(), [128, 128]);
    // A single piece at the end, then the same input spanning two blocks.
    for first in [LANES, 0] {
        let range = first..selected.commands;
        let n = range.len() as u32;
        let input = Input {
            commands: &selected.indirect,
            stride: selected.commands,
            range: range.clone(),
            geometry: &geometry,
            index_word: 0,
            capacity: n * 6,
        };
        let joined = Joined::new(&gpu, &programs, input)?;
        let (draws, indices) = read(&gpu, &joined, |pass| {
            selected.prepare(
                &gpu,
                pass,
                &view,
                &Default::default(),
                128,
                &[Frame::default(); 4],
                128,
                &Default::default(),
                crate::PieceDetail::Shaded,
            );
        })?;
        assert_eq!(draws[0], [n * 3, 1, 0, 0, 16]);
        assert!(draws[1..].iter().all(|cmd| cmd[..2] == [0, 0]));
        let expected: Vec<_> = range.flat_map(|i| [4 * i + 1, 4 * i + 3, 4 * i]).collect();
        assert_eq!(&indices[..expected.len()], expected);
    }
    Ok(())
}

#[test]
fn invalid_inputs_fail_before_dispatch() -> Result<()> {
    assert_eq!(grid(65_535, u32::MAX)?, [65_535, 1]);
    assert_eq!(grid(65_536, u32::MAX)?, [32_768, 2]);
    assert!(grid(0, 4).is_err());
    assert!(grid(1, 3).is_err());
    assert!(grid(17, 4).is_err());
    assert!(grid(u32::MAX, u32::MAX).is_err());

    let gpu = Gpu::headless()?;
    let programs = load(&gpu)?;
    let commands = initialized(&gpu, "commands", &[0; 160], BufferUsages::STORAGE)?;
    let geometry = initialized(&gpu, "geometry", &[0; 24], BufferUsages::STORAGE)?;
    let plain = initialized(&gpu, "plain", &[0; 160], BufferUsages::INDEX)?;
    let input =
        || Input { commands: &commands, stride: 2, range: 0..2, geometry: &geometry, index_word: 0, capacity: 6 };
    for bad in [
        Input { range: 1..1, ..input() },
        Input { range: 1..3, ..input() },
        Input { stride: 3, ..input() },
        Input { stride: u32::MAX, ..input() },
        Input { capacity: 0, ..input() },
        Input { capacity: 3, ..input() },
        Input { capacity: 8, ..input() },
        Input { capacity: u32::MAX, ..input() },
        Input { index_word: 1, ..input() },
        Input { index_word: u32::MAX, ..input() },
        Input { commands: &plain, ..input() },
        Input { geometry: &plain, ..input() },
    ] {
        let fault = Joined::new(&gpu, &programs, bad).err().unwrap();
        assert!(fault.cause.contains("piece") && !fault.fix.is_empty());
    }
    gpu.check()
}
