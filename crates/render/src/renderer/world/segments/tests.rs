use super::*;
use crate::pose::Pose;
use agentengine_assets::Lod;
use agentengine_core::{Aabb, Vec3};

// With 128 pixels per metre at unit distance, the switches are at 2, 4, 8 and 16 metres.
fn piece(center: [f32; 3], mut first_index: u32) -> Piece {
    let bounds = Aabb::new(Vec3::from(center) - Vec3::ONE, Vec3::splat(2.));
    let levels = [0., 1. / 64., 1. / 32., 1. / 16., 1. / 8.]
        .into_iter()
        .zip([48, 24, 12, 6, 3])
        .map(|(edge, indices)| {
            let level = Lod { first_index, indices, edge };
            first_index += indices;
            level
        })
        .collect();
    Piece { bounds, levels, normal_errors: vec![0.; 5], parent: None }
}

fn camera() -> View {
    View {
        pose: Pose::default(),
        near: 0.1,
        far: 100.,
        width: 1.,
        height: 1.,
        shift: [0.; 2],
        parallel: false,
        shadow_anchor: [0.; 3],
        mirror: None,
    }
}

fn commands(
    gpu: &Gpu,
    selection: &Selection,
    view: &View,
    casters: &[Vec<Plane>; 3],
    frames: &[Frame; 4],
    lamps: &Lamps,
) -> Result<Vec<[u32; 5]>> {
    at_detail(gpu, selection, view, casters, frames, lamps, PieceDetail::Shaded)
}

fn at_detail(
    gpu: &Gpu,
    selection: &Selection,
    view: &View,
    casters: &[Vec<Plane>; 3],
    frames: &[Frame; 4],
    lamps: &Lamps,
    detail: PieceDetail,
) -> Result<Vec<[u32; 5]>> {
    let read = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("piece readback"),
        size: selection.indirect.size(),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        selection.prepare(gpu, &mut pass, view, casters, 256, frames, 256, lamps, detail);
    }
    encoder.copy_buffer_to_buffer(&selection.indirect, 0, &read, 0, read.size());
    let result = gpu.map_read(&read, gpu.submit(encoder)?)?;
    Ok(bytemuck::cast_slice(&result).to_vec())
}

#[test]
fn depth_checks_the_whole_shifted_box_in_camera_space() -> Result<()> {
    let gpu = Gpu::headless()?;
    let view = View {
        pose: Pose { axes: [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]], origin: [100., 2., -20.] },
        height: 0.5,
        shift: [0.25, -0.125],
        ..camera()
    };
    let stretched = Pose { axes: [[2., 0., 0.], [0.5, 1., 0.], [0., 0., 1.]], origin: [4., 1., -10.] };
    let draws = [view.pose, view.pose.mul(&stretched)].map(|pose| Draw {
        model: pose.rows(),
        first_instance: 17,
        ..Default::default()
    });
    let table = initialized(&gpu, "draws", bytemuck::cast_slice(&draws), BufferUsages::STORAGE)?;
    let mut builder = Builder::new(&mut Depth::default());
    let page = [piece([4., 1., -10.], 0), piece([0., 0., -3.], 93), piece([0., 0., -1.05], 186)];
    builder.add(&page, 0, 0, 0, 0., 1.)?;
    builder.add(&[piece([0.; 3], 279)], 0, 0, 1, 0.5, 1.)?;
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    let mut frames = [Frame::default(); 4];
    frames[0].camera = view.pose.origin.map(|x| x as f32);
    frames[1].clip[1][1] = 0.5;
    frames[2].clip[1][1] = 0.125;
    frames[3].clip[1][1] = 0.25;
    let side = |d| vec![Plane { normal: [1., 0., 0.], d }];
    let casters = [side(100.), side(93.), side(97.)];
    let run = |lamps| commands(&gpu, &selection, &view, &casters, &frames, lamps);
    let spot = Lamps::default();
    let original = run(&spot)?;
    assert!(original[..4].iter().all(|d| d[1] == 1));
    let made = gpu.pipelines_made();
    let check = |cells: &[f32], expected: [u32; 4]| -> Result<()> {
        selection.set_depth(&gpu, &view, Some(cells));
        let all = run(&spot)?;
        assert_eq!(all[4..], original[4..]);
        for (i, count) in expected.into_iter().enumerate() {
            assert_eq!(all[i][1], count, "piece {i}");
            if count != 0 {
                assert_eq!(all[i], original[i]);
            }
        }
        Ok(())
    };
    let mut cells = vec![5.; 256 * 144];
    check(&cells, [0, 1, 1, 0])?;
    // At x = 3..5 and depth = 9..11, the far face reaches column 130
    // and the near one reaches 167. Row 30 is above the centre of the image.
    for (x, y) in [(130, 30), (167, 30), (150, 23), (145, 53)] {
        let i = y * 256 + x;
        cells[i] = f32::INFINITY;
        check(&cells, [1; 4])?;
        cells[i] = 5.;
    }
    // Only the sheared box with its extra half metre reaches this cell.
    cells[30 * 256 + 199] = f32::INFINITY;
    check(&cells, [0, 1, 1, 1])?;
    // The ordinary box begins at nine metres, the wider one at 8.5.
    cells.fill(9.);
    check(&cells, [1; 4])?;
    cells.fill(8.75);
    check(&cells, [0, 1, 1, 1])?;
    // Even a very close blocker must leave the near-plane crossing alone.
    cells.fill(0.2);
    check(&cells, [0, 0, 1, 0])?;
    selection.set_depth(&gpu, &view, None);
    assert_eq!(run(&spot)?, original);
    check(&cells[..cells.len() - 1], [1; 4])?;

    let lamps = Lamps { focal: 128., balls: vec![[90., 3., -24., 2.]] };
    let lit = run(&lamps)?;
    assert_eq!(lit[12..].iter().map(|d| d[1]).collect::<Vec<_>>(), [1, 0, 0, 1]);
    selection.set_depth(&gpu, &view, Some(&cells));
    let hidden = run(&lamps)?;
    assert_eq!(hidden[0][1], 0);
    assert_eq!(hidden[4..], lit[4..]);
    assert_eq!(run(&lamps)?, lit);
    assert_eq!(gpu.pipelines_made(), made);
    Ok(())
}

#[test]
fn edge_cells_and_invalid_depths_keep_visible_pieces() -> Result<()> {
    let gpu = Gpu::headless()?;
    let draw = Draw { model: Pose::default().rows(), ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let mut builder = Builder::default();
    let page = [piece([-10., 10., -10.], 0), piece([10., -10., -10.], 93), piece([0., 0., -10.], 186)];
    builder.add(&page, 0, 0, 0, 0., 1.)?;
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    let run = |view: &View, cells: &[f32]| -> Result<_> {
        selection.set_depth(&gpu, view, Some(cells));
        let all = commands(&gpu, &selection, view, &Default::default(), &[Frame::default(); 4], &Lamps::default())?;
        Ok([all[0][1], all[1][1], all[2][1]])
    };
    let mut cells = vec![5.; 256 * 144];
    assert_eq!(run(&camera(), &cells)?, [0; 3]);
    cells[0] = f32::INFINITY;
    assert_eq!(run(&camera(), &cells)?, [1, 0, 0]);
    cells[0] = 5.;
    cells[256 * 144 - 1] = 9.;
    assert_eq!(run(&camera(), &cells)?, [0, 1, 0]);
    cells.fill(5.);
    for invalid in [0., -1., f32::NAN, f32::NEG_INFINITY] {
        cells[72 * 256 + 128] = invalid;
        assert_eq!(run(&camera(), &cells)?, [0, 0, 1]);
    }
    cells.fill(5.);
    let parallel = View { parallel: true, width: 15., height: 15., ..camera() };
    assert_eq!(run(&parallel, &cells)?, [1; 3]);
    assert_eq!(run(&View { mirror: Some(-20.), ..camera() }, &cells)?, [1; 3]);
    Ok(())
}

#[test]
fn four_lists_keep_page_order_and_draw_rows() -> Result<()> {
    let gpu = Gpu::headless()?;
    let draws =
        [17, 42].map(|first_instance| Draw { model: Pose::default().rows(), first_instance, ..Default::default() });
    let table =
        initialized(&gpu, "draws", bytemuck::cast_slice(&draws), BufferUsages::STORAGE | BufferUsages::COPY_DST)?;
    let mut builder = Builder::default();
    let page = [piece([0., 0., -10.], 0), piece([0., 0., 10.], 93)];
    assert_eq!(builder.add(&page, 200, 37, 1, 0., 1.)?, 0..2);
    assert_eq!(builder.add(&[piece([0., 0., -20.], 0)], 500, -2, 0, 0., 1.)?, 2..3);
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    assert_eq!(selection.commands, 3);
    assert!(selection.issued.is_empty());
    let mut frames = [Frame::default(); 4];
    frames[1].clip[1][1] = 0.5;
    frames[2].clip[1][1] = 0.0625;
    frames[3].clip[1][1] = 0.25;
    frames[3].camera = [0., 0., -12.];
    let front = Plane { normal: [0., 0., 1.], d: 0. };
    let back = Plane { normal: [0., 0., -1.], d: 0. };
    let casters = [vec![front], vec![back], vec![front]];
    let all = commands(&gpu, &selection, &camera(), &casters, &frames, &Lamps::default())?;
    let base = (-2i32) as u32;
    assert_eq!(&all[0..3], &[[6, 1, 284, 37, 42], [48, 0, 293, 37, 42], [3, 1, 590, base, 17]]);
    assert_eq!(&all[3..6], &[[24, 1, 248, 37, 42], [48, 0, 293, 37, 42], [24, 1, 548, base, 17]]);
    assert_eq!(&all[6..9], &[[48, 0, 200, 37, 42], [3, 1, 383, 37, 42], [48, 0, 500, base, 17]]);
    assert_eq!(&all[9..], &[[48, 1, 200, 37, 42], [48, 0, 293, 37, 42], [12, 1, 572, base, 17]]);

    // A caster just beyond the receiver planes can still affect the edge
    // through the sun filter. At 64 texels/metre, keep 16 texels but not 48.
    let edge = |d| [vec![Plane { d, ..front }], vec![], vec![Plane { d, ..front }]];
    let near = commands(&gpu, &selection, &camera(), &edge(8.75), &frames, &Lamps::default())?;
    let far = commands(&gpu, &selection, &camera(), &edge(8.25), &frames, &Lamps::default())?;
    assert_eq!((near[4][1], far[4][1]), (1, 0));
    assert_eq!(near[10][1], 0);
    assert_eq!(&near[..3], &all[..3]);
    // A new draw row and an empty shadow set must both take effect without rebuilding the lists.
    let pose = Pose { origin: [0., 0., 20.], ..Pose::default() };
    let moved = Draw { model: pose.rows(), first_instance: 75, ..Default::default() };
    gpu.queue.write_buffer(&table, 0, bytemuck::bytes_of(&moved));
    let next = commands(&gpu, &selection, &camera(), &Default::default(), &frames, &Lamps::default())?;
    assert_eq!(next[2], [48, 1, 500, base, 75]);
    assert!(next[3..].iter().all(|d| d[1] == 0));
    Ok(())
}

#[test]
fn a_lamp_list_uses_the_nearest_reaching_light_or_keeps_everything() -> Result<()> {
    let gpu = Gpu::headless()?;
    let draw = Draw { model: Pose::default().rows(), first_instance: 11, ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let mut builder = Builder::default();
    let pieces = [piece([0., 0., -10.], 0), piece([0., 0., -20.], 93), piece([0., 0., -50.], 186)];
    builder.add(&pieces, 0, 0, 0, 0., 1.)?;
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    let read = |balls| {
        let lamps = Lamps { focal: 128., balls };
        let casters = [vec![], vec![], vec![Plane { normal: [0., 0., -1.], d: 0. }]];
        commands(&gpu, &selection, &camera(), &casters, &[Frame::default(); 4], &lamps)
    };
    let balls = vec![[0., 0., -15., 4.], [0., 0., -10., 2.], [0., 0., -22., 0.5]];
    let all = read(balls)?;
    assert_eq!(&all[9..], &[[48, 1, 0, 0, 11], [12, 1, 165, 0, 11], [48, 0, 186, 0, 11]]);
    for balls in [vec![], vec![[0., 0., 0., 1.]; 25]] {
        let all = read(balls)?;
        assert!(all[9..].iter().all(|d| d[..2] == [48, 1]));
    }
    Ok(())
}

#[test]
fn shifted_frusta_test_the_box_and_orthographic_error_is_independent_of_depth() -> Result<()> {
    let gpu = Gpu::headless()?;
    let draw = Draw { model: Pose::default().rows(), ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let mut builder = Builder::default();
    let mut tall = piece([40., 0., -10.], 186);
    tall.bounds.position.y = -40.;
    tall.bounds.size.y = 80.;
    let outside = piece([35., 0., -10.], 279);
    let first = [piece([0., 0., -10.], 0), piece([20., 0., -10.], 93), tall, outside.clone()];
    let second = [piece([8., 0., -10.], 0), piece([8., -2., -80.], 93)];
    builder.add(&first, 0, 0, 0, 0., 1.)?;
    builder.add(&[outside], 0, 0, 0, 0.5, 1.)?;
    builder.add(&second, 400, 0, 0, 0., 1.)?;
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    let main = |view: &View| -> Result<Vec<_>> {
        let all = commands(&gpu, &selection, view, &Default::default(), &[Frame::default(); 4], &Lamps::default())?;
        Ok(all[..7].iter().map(|d| d[0] * d[1]).collect())
    };
    // At z = -10 the image covers x = 10..30. Only the margin saves the fifth piece.
    let perspective = View { shift: [2., 0.], ..camera() };
    assert_eq!(main(&perspective)?, [0, 3, 0, 0, 3, 6, 0]);
    let parallel = View { width: 4., height: 4., shift: [7., 0.], parallel: true, ..camera() };
    assert_eq!(main(&parallel)?, [0, 0, 0, 0, 0, 12, 12]);
    assert_eq!(main(&View { mirror: Some(0.), ..parallel })?, [0, 0, 0, 0, 0, 12, 0]);
    Ok(())
}

#[test]
fn projected_error_uses_distance_to_the_box_and_the_largest_stretch() -> Result<()> {
    let gpu = Gpu::headless()?;
    let draws = [
        Pose::default(),
        Pose { axes: [[2.4, 3.2, 0.], [-0.4, 0.3, 0.], [0., 0., 2.]], origin: [0., 0., -16.25] },
        Pose { axes: [[1., 0., 0.], [1., 1., 0.], [0., 0., 1.]], origin: [0., 0., -7.1] },
        Pose { axes: [[0., 4., 0.], [-0.25, 0., 0.], [0., 0., 1.]], origin: [0., 30., -10.] },
    ]
    .map(|pose| Draw { model: pose.rows(), ..Default::default() });
    let table = initialized(&gpu, "draws", bytemuck::cast_slice(&draws), BufferUsages::STORAGE)?;
    let mut builder = Builder::default();
    let mut deep = piece([0., 0., -10.], 0);
    deep.bounds = Aabb::new(Vec3::new(-1., -1., -19.), Vec3::new(2., 2., 18.));
    let mut flat = piece([0., 0., -10.], 93);
    flat.bounds = Aabb::new(Vec3::new(-100., -1., -10.), Vec3::new(200., 2., 0.));
    builder.add(&[deep, flat], 0, 0, 0, 0., 1.)?;
    let cube = [piece([0.; 3], 0)];
    builder.add(&cube, 0, 0, 1, 0., 1.)?;
    builder.add(&cube, 0, 0, 1, 0., 2.)?;
    builder.add(&cube, 0, 0, 2, 0., 1.)?;
    let mut long = piece([0.; 3], 0);
    long.bounds = Aabb::new(Vec3::new(-6., -0.25, -0.125), Vec3::new(12., 0.5, 0.25));
    builder.add(&[long], 0, 0, 3, 0., 1.)?;
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    let all = commands(&gpu, &selection, &camera(), &Default::default(), &[Frame::default(); 4], &Lamps::default())?;
    // The deep box comes within a metre. The wide one is ten metres away even at its nearest point.
    // Draw 1 stretches by four, draw 2 by more than either column length, draw 3 reaches into view.
    assert_eq!(all[..6].iter().map(|d| d[0] * d[1]).collect::<Vec<_>>(), [48, 6, 24, 48, 24, 24]);
    Ok(())
}

#[test]
fn a_change_of_normals_can_keep_detail_on_just_one_piece() -> Result<()> {
    let gpu = Gpu::headless()?;
    let draw = Draw { model: Pose::default().rows(), ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let mut builder = Builder::default();
    let smooth = piece([0., 0., -10.], 0);
    let mut fine = piece([0., 0., -10.], 93);
    let mut rough = piece([0., 0., -10.], 186);
    // At 9 metres the first change projects to 1.42 pixels and the next to 2.84.
    fine.normal_errors[1..].copy_from_slice(&[0.1, 0.2, 0.2, 0.2]);
    rough.normal_errors[1..].fill(0.2);
    builder.add(&[smooth, fine, rough], 0, 0, 0, 0., 1.)?;
    let selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    let read = |detail| -> Result<_> {
        let lamps = Lamps { focal: 128., balls: vec![[0., 0., 0., 20.]] };
        let all = at_detail(&gpu, &selection, &camera(), &Default::default(), &[Frame::default(); 4], &lamps, detail)?;
        assert_eq!(&all[9..], &all[..3]);
        Ok([all[0][0], all[1][0], all[2][0]])
    };
    assert_eq!(read(PieceDetail::Pixel)?, [6, 6, 6]);
    assert_eq!(read(PieceDetail::HalfPixel)?, [12, 12, 12]);
    assert_eq!(read(PieceDetail::default())?, [6, 24, 48]);
    assert_eq!(read(PieceDetail::Original)?, [48, 48, 48]);
    Ok(())
}

#[test]
fn dense_rows_cover_each_piece_once_even_across_the_dispatch_limit() -> Result<()> {
    assert_eq!(grid(65_535 * 64, u32::MAX)?, [65_535, 1]);
    assert_eq!(grid(65_535 * 64 + 1, u32::MAX)?, [32_768, 2]);
    let [x, y] = grid(u32::MAX / VIEWS, u32::MAX)?;
    assert!(x <= 65_535 && y <= 65_535 && x * y * LANES >= u32::MAX / VIEWS);
    assert!(grid(257, 2).is_err());
    assert!(grid(1, 0).is_err());

    let gpu = Gpu::headless()?;
    let draw = Draw { model: Pose::default().rows(), first_instance: 9, ..Default::default() };
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&draw), BufferUsages::STORAGE)?;
    let mut builder = Builder::default();
    let detailed = [piece([0., 0., -10.], 0)];
    let mut original = detailed.clone();
    original[0].levels.truncate(1);
    original[0].normal_errors.truncate(1);
    for i in 0u32..129 {
        let page = if i.is_multiple_of(2) { &detailed } else { &original };
        assert_eq!(builder.add(page, i * 93, 3, 0, 0., 1.)?, i..i + 1);
    }
    let mut selection = builder.finish(&gpu, Some(&load(&gpu)?), &table)?.unwrap();
    // Exercise both rows and the tail guard without a multi-million-piece allocation.
    selection.groups = grid(selection.commands, 2)?;
    assert_eq!(selection.groups, [2, 2]);
    let all = commands(&gpu, &selection, &camera(), &Default::default(), &[Frame::default(); 4], &Lamps::default())?;
    for (i, command) in all[..129].iter().enumerate() {
        let (indices, offset) = if i.is_multiple_of(2) { (6, 84) } else { (48, 0) };
        assert_eq!(*command, [indices, 1, i as u32 * 93 + offset, 3, 9]);
    }
    assert!(all[129..].iter().all(|d| d[1] == 0));
    Ok(())
}

#[test]
fn invalid_pages_leave_both_tables_unchanged() -> Result<()> {
    let mut builder = Builder::default();
    let good = piece([0., 0., -10.], 0);
    let page = std::slice::from_ref(&good);
    assert_eq!(builder.add(page, 0, 0, 0, 0., 1.)?, 0..1);
    let mut broken = vec![good.clone(); 9];
    broken[0].levels.clear();
    broken[1].levels[0].edge = 1.;
    broken[2].levels[1].edge = f32::NAN;
    broken[3].levels[3].edge = 0.;
    broken[4].levels[2].indices = 5;
    broken[5].levels[4].first_index = u32::MAX;
    broken[6].bounds.size.y = -1.;
    broken[7].normal_errors.clear();
    broken[8].normal_errors[1] = f32::NAN;
    for bad in broken {
        let fault = builder.add(&[good.clone(), bad], 0, 0, 7, 0., 1.).unwrap_err();
        assert!(fault.cause.contains("Piece 1 of draw 7") && !fault.fix.is_empty());
    }
    assert!(builder.add(page, u32::MAX - 92, 0, 0, 0., 1.).is_err());
    assert!(builder.add(page, 0, 0, 0, -1., 1.).is_err());
    assert!(builder.add(page, 0, 0, 0, 0., f32::INFINITY).is_err());
    assert_eq!(builder.add(page, u32::MAX - 93, 0, 0, 0., 1.)?, 1..2);
    assert_eq!(builder.pieces[1].first, 5);
    assert_eq!(builder.levels.len(), 10);
    Ok(())
}

#[test]
fn finish_never_compiles_a_pipeline_and_checks_draw_rows() -> Result<()> {
    let gpu = Gpu::headless()?;
    let table = initialized(&gpu, "draws", bytemuck::bytes_of(&Draw::default()), BufferUsages::STORAGE)?;
    let before = gpu.pipelines_made();
    assert!(Builder::default().finish(&gpu, None, &table)?.is_none());
    let build = |draw, pipeline: Option<&ComputePipeline>| {
        let mut builder = Builder::default();
        builder.add(&[piece([0.; 3], 0)], 0, 0, draw, 0., 1.)?;
        builder.finish(&gpu, pipeline, &table)
    };
    assert!(build(0, None).err().unwrap().fix.contains("finish_loading"));
    assert_eq!(gpu.pipelines_made(), before);
    let pipeline = load(&gpu)?;
    assert!(build(1, Some(&pipeline)).err().unwrap().cause.contains("draw"));
    let selection = build(0, Some(&pipeline))?.unwrap();
    assert_eq!(selection.indirect.size(), 4 * 20);
    assert_eq!(selection.indirect.usage(), BufferUsages::STORAGE | BufferUsages::INDIRECT | BufferUsages::COPY_SRC);
    assert_eq!(gpu.pipelines_made(), before + 1);
    Ok(())
}
