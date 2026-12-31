use super::{EACH, relative};
use crate::{Material, Node, ProbeGrid, Probes, Quality, Rays, Renderer, Scene, View, library};
use agentengine_core::{Basis, Color, Result, Transform3D, Vec3};
use agentengine_gpu::{Gpu, Graph, wgpu::*};
use std::sync::Arc;

#[test]
fn shifted_homes_keep_their_last_centimetre_at_a_large_origin() {
    let origin = [67_108_864., -33_554_432., 1_048_576.];
    let home = [origin[0] + 0.125, origin[1] - 0.375, origin[2] + 0.01];
    assert_eq!(relative(&[home, origin], origin), [[0.125, -0.375, 0.01, 0.], [0.; 4]]);
}

#[test]
fn both_probe_kernels_validate_without_a_ray_device() -> Result<()> {
    let text = agentengine_gpu::compose("ray_probes.wgsl")?;
    assert!(text.contains("fn trace_probes(") && text.contains("fn exclude_probes("));
    Ok(())
}

fn words(gpu: &Gpu, seen: &Texture) -> Result<Vec<[f32; 4]>> {
    let size = seen.size();
    assert_eq!(size.width, 16 * 6 * 16);
    let row = size.width * 16;
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("packed probe surfaces"),
        size: u64::from(row) * u64::from(size.height),
        usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
    encoder.copy_texture_to_buffer(seen.as_image_copy(), TexelCopyBufferInfo { buffer: &buffer, layout }, size);
    let bytes = gpu.map_read(&buffer, gpu.submit(encoder)?)?;
    Ok(bytemuck::pod_collect_to_vec(&bytes))
}

// Each major component is exactly one in magnitude, so a length along it is face depth.
fn direction(x: usize, y: usize) -> [f64; 3] {
    let [u, v] = [x, y].map(|n| (n % 16) as f64 * (2. / 15.) - 1.);
    [[1., -v, u], [-1., -v, -u], [u, 1., -v], [u, -1., v], [-u, -v, 1.], [u, -v, -1.]][x / 16 % 6]
}

// A third reading independent of raster interpolation and of ray queries.
fn analytic(at: Vec3, x: usize, y: usize, card: bool) -> f64 {
    let dir = direction(x, y);
    if card {
        return (3.6 - f64::from(at.z)) / dir[2];
    }
    let mut near = f64::NEG_INFINITY;
    let mut far = f64::INFINITY;
    for ((a, d), half) in at.to_array().map(f64::from).into_iter().zip(dir).zip([2.3, 2.7, 3.1]) {
        let (one, two) = ((-half - a) / d, (half - a) / d);
        near = near.max(one.min(two));
        far = far.min(one.max(two));
    }
    if far < near || far < 0. {
        0.
    } else if near < 0. {
        -far
    } else {
        near
    }
}

/// The middle of the fold lies between two of the 4096 codes. Cards round a drawn normal to either of them.
fn same_normal(a: f32, b: f32) -> bool {
    let [a, b] = [a, b].map(|code| [code as u32 & 4095, code as u32 >> 12]);
    a[0].abs_diff(b[0]) + a[1].abs_diff(b[1]) <= 1
}

#[test]
fn a_normal_may_be_one_code_off_and_no_more() {
    // Pairs that lavapipe has drawn and traced, on both axes.
    for (a, b) in [(2048., 2047.), (8388608., 8384512.), (8392703., 8388607.), (16775168., 16775167.)] {
        assert!(same_normal(a, b) && same_normal(b, a) && same_normal(a, a));
    }
    // Two codes, one on each axis, and the next number after a whole row.
    for (a, b) in [(2048., 2046.), (4097., 0.), (4096., 4095.)] {
        assert!(!same_normal(a, b), "{a} {b}");
    }
}

fn compare(gpu: &Gpu, renderer: &Renderer, card: bool) -> Result<[usize; 3]> {
    let report = renderer.probes().unwrap();
    assert!(report.ray_revision.is_some(), "{:?}", report.ray_fault);
    assert_eq!(report.ray_queries, EACH * report.points as u64);
    let (a, b) = renderer.probe_words().expect("both atlases submitted");
    let (a, b) = (words(gpu, a)?, words(gpu, b)?);
    assert_eq!(a.len(), b.len());
    let mut counts = [0; 3];
    let mut different = [0; 6];
    let mut locations = [0; 3];
    let mut by_location = [[0usize; 6]; 3];
    let mut depth_error = [0f32; 3];
    let mut any = [0; 3];
    let mut worst = 0f32;
    let mut relative = 0f32;
    let mut geometric = [0; 2];
    let mut peak = [0f64; 2];
    let mut normals = std::collections::BTreeMap::new();
    let mut first = None;
    for (index, (&drawn, &traced)) in a.iter().zip(&b).enumerate() {
        // Enumerate the physical image, independently of either shader's addressing.
        let (x, y) = (index % 1536, index / 1536);
        let home = y / 16 * 16 + x / 96;
        if home >= report.points {
            assert_eq!(traced, [0.; 4], "unused slot {home}");
            continue;
        }
        let (d, t) = (drawn[3], traced[3]);
        // Classify from the reference alone. On each face, a surface
        // interior has eight neighbours with the same material, normal
        // and side. Report seams and silhouettes separately, counting
        // all three groups against the same limits.
        let location = if matches!(x % 16, 0 | 15) || matches!(y % 16, 0 | 15) {
            0
        } else if [index - 1536, index, index + 1536].into_iter().all(|middle| {
            a[middle - 1..=middle + 1]
                .iter()
                .all(|w| w[..3] == drawn[..3] && (w[3] == 0.) == (d == 0.) && (w[3] < 0.) == (d < 0.))
        }) {
            2
        } else {
            1
        };
        locations[location] += 1;
        counts[if d == 0. {
            0
        } else if d < 0. {
            1
        } else {
            2
        }] += 1;
        if t == 0. {
            assert_eq!(traced, [0.; 4]);
        }
        assert!(drawn.iter().chain(&traced).all(|x| x.is_finite()));
        if !card || d != 0. || t != 0. {
            let expected = analytic(report.probes[home].at, x, y, card);
            for (i, measured) in [d, t].into_iter().enumerate() {
                let delta = (expected - f64::from(measured)).abs();
                geometric[i] += usize::from(delta > 2e-5 * expected.abs().max(1.));
                peak[i] = peak[i].max(delta);
            }
        }
        if drawn[1] != traced[1] {
            *normals.entry((drawn[1] as u32, traced[1] as u32)).or_insert(0usize) += 1;
        }
        let error = (d - t).abs();
        worst = worst.max(error);
        if d != 0. {
            relative = relative.max(error / d.abs());
        }
        depth_error[location] = depth_error[location].max(error);
        let failures = [
            (d == 0.) != (t == 0.),
            (d < 0.) != (t < 0.),
            drawn[0] != traced[0],
            !same_normal(drawn[1], traced[1]),
            drawn[2] != traced[2],
            error > 2e-5 * d.abs().max(1.),
        ];
        if failures.contains(&true) {
            any[location] += 1;
            first.get_or_insert((home, x % 96, y % 16, drawn, traced));
        }
        for (total, failed) in by_location[location].iter_mut().zip(failures) {
            *total += usize::from(failed);
        }
        for (total, failed) in different.iter_mut().zip(failures) {
            *total += usize::from(failed);
        }
    }
    eprintln!("miss, back, front {counts:?}, differences in miss, sign, color, normal, glow, depth {different:?}");
    eprintln!("maximum absolute depth error {worst}, first difference {first:?}");
    for (i, name) in ["seams", "contours", "interiors"].into_iter().enumerate() {
        eprintln!("{name} {}/{}, {:?}, peak depth {}", any[i], locations[i], by_location[i], depth_error[i]);
    }
    eprintln!("geometric depth differences [drawn, traced] {geometric:?}, peak {peak:?}, normals {normals:?}");
    // Raster interpolation can shift a depth by millimetres. Keep its
    // strict deltas above, but use the geometric intersection for the
    // fine tolerance. Bound the difference from the drawing on every hit.
    eprintln!("maximum relative depth error against the drawing {relative}");
    assert_eq!(geometric[1], 0);
    assert!(relative <= 0.05);
    assert_eq!(counts.iter().sum::<usize>(), report.points * EACH as usize);
    assert_eq!(different[..5], [0; 5], "first difference {first:?}");
    Ok(counts)
}

fn view() -> View {
    // Cross the atlas row boundary with the last grid. Grids have different
    // spacing so the baker's search order differs from their address order.
    let grids = vec![
        ProbeGrid { center: Vec3::new(0.025, -0.163, 8.), size: Vec3::new(16., 1., 1.), spacing: 1. },
        ProbeGrid { center: Vec3::new(0.025, -0.163, 0.406), size: Vec3::splat(0.2), spacing: 0.2 },
    ];
    let mut view = View { layers: 1, ..Default::default() };
    view.environment.probes = Some(Arc::new(Probes { grids, layers: 2, ..Default::default() }));
    view.environment.rays = Some(Rays { probes: true, ..Default::default() });
    view
}

fn capture(gpu: &Gpu, node: Node) -> Result<Renderer> {
    let mut scene = Scene::new();
    scene.add(Node { layers: 2, ..node });
    // The ordinary camera sees another mesh. It must never enter the capture.
    scene.add(Node { layers: 1, ..Node::from(library::cuboid(Vec3::splat(1.))?) });
    let quality = Quality { size: [96, 64], samples: 1, shadow_size: 32, ..Default::default() };
    let mut renderer = Renderer::new(gpu, "no folder", quality)?;
    let view = view();
    renderer.load(gpu, &scene, &view)?;
    renderer.finish_loading();
    let made = gpu.pipelines_made();
    renderer.draw(gpu, &mut Graph::new(gpu, 0)?, &scene, &view)?.0.wait(gpu)?;
    assert_eq!(gpu.pipelines_made(), made);
    Ok(renderer)
}

#[test]
fn every_drawn_word_including_the_seams_sky_and_single_sided_backs() -> Result<()> {
    let gpu = Gpu::with_rays()?;
    if let Err(fault) = gpu.can_trace() {
        eprintln!("Skipping the hardware comparison. {fault}");
        return Ok(());
    }
    let material = Material::new(library::Standard {
        albedo: Color::rgb(0.8, 0.3, 0.6),
        emission: Color::rgb(0., 1., 0.),
        emission_energy: 2.,
        ..Default::default()
    });
    let basis = Basis::from_scale(Vec3::new(2.3, 2.7, 3.1));
    let cuboid = Node::from(library::cuboid(Vec3::splat(2.))?)
        .material(material)
        .at(Transform3D { basis, ..Transform3D::IDENTITY });
    let [miss, back, front] = compare(&gpu, &capture(&gpu, cuboid)?, false)?;
    assert!(miss > 0 && front > 0);
    assert_eq!(back, EACH as usize);
    Ok(())
}

#[cfg(feature = "models")]
fn card(reverse: bool, double_sided: bool, mirror: bool) -> Result<Node> {
    use crate::{Mesh, Surface, Texture, models};
    use agentengine_core::Vec2;

    let image = Texture::rgba8(2, 1, vec![0, 255, 0, 0, 0, 255, 0, 255])?;
    let cut =
        Material::new(models::CutLook { albedo_texture: image, alpha_cut: 0.5, double_sided, ..Default::default() });
    let mesh = Mesh::single(Surface {
        positions: vec![Vec3::new(-1., -1., 0.), Vec3::new(1., -1., 0.), Vec3::new(1., 1., 0.), Vec3::new(-1., 1., 0.)],
        normals: vec![Vec3::new(0., 0., 1.); 4],
        uv: vec![Vec2::ZERO, Vec2::new(1., 0.), Vec2::new(1., 1.), Vec2::new(0., 1.)],
        indices: if reverse { vec![0, 1, 2, 0, 2, 3] } else { vec![0, 2, 1, 0, 3, 2] },
        ..Default::default()
    })?;
    let place = Transform3D { basis: Basis::from_scale(Vec3::new(2.7, 2.1, 1.)), origin: Vec3::new(0.18, 0.13, 3.6) };
    if mirror {
        let reflection = Transform3D { basis: Basis::from_scale(Vec3::new(-1., 1., 1.)), ..Transform3D::IDENTITY };
        let copy = crate::Instance { transform: reflection, ..Default::default() };
        Ok(Node::from(crate::MultiMesh::new(mesh, vec![copy])).material(cut).at(place))
    } else {
        Ok(Node::from(mesh).material(cut).at(place))
    }
}

#[cfg(feature = "models")]
#[test]
fn cutout_holes_and_both_sides_of_the_card_use_the_drawn_coverage() -> Result<()> {
    let gpu = Gpu::with_rays()?;
    if let Err(fault) = gpu.can_trace() {
        eprintln!("Skipping the cutout comparison. {fault}");
        return Ok(());
    }
    let [miss, back, front] = compare(&gpu, &capture(&gpu, card(false, false, false)?)?, true)?;
    assert!(miss > 0 && back + front > 0);
    Ok(())
}

#[cfg(feature = "models")]
#[test]
fn cutout_coverage_follows_winding_two_sided_materials_and_mirrored_copies() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::with_rays()?;
    if let Err(fault) = gpu.can_trace() {
        eprintln!("Skipping the cutout comparison. {fault}");
        return Ok(());
    }
    for (reverse, double, mirror) in
        [(false, false, false), (true, false, false), (false, true, false), (false, false, true)]
    {
        let r = capture(&gpu, card(reverse, double, mirror)?)?;
        let (drawn, traced) = r.probe_words().unwrap();
        let a = words(&gpu, drawn)?;
        let b = words(&gpu, traced)?;
        let mut visible = [false; 2];
        for (i, (d, t)) in a.iter().zip(&b).enumerate() {
            let (x, y) = (i % 1536, i / 1536);
            if y >= 16 && x >= 96 {
                continue;
            }
            assert_eq!(d[3] != 0., t[3] != 0., "at {i}, reverse {reverse}, double {double}, mirror {mirror}");
            visible[y / 16] |= t[3] != 0.;
        }
        let turns = reverse != mirror;
        assert_eq!(visible, [double || !turns, double || turns]);
    }
    Ok(())
}

#[test]
fn the_meshes_of_the_probes_go_when_their_rays_do() -> Result<()> {
    let gpu = Gpu::with_rays()?;
    if let Err(fault) = gpu.can_trace() {
        eprintln!("Skipping the end of the ray meshes. {fault}");
        return Ok(());
    }
    let mut scene = Scene::new();
    scene.add(Node { layers: 2, ..Node::from(library::cuboid(Vec3::ONE)?) });
    let on = view();
    let mut off = on.clone();
    off.environment.rays = None;
    let mut none = off.clone();
    none.environment.probes = None;
    let quality = Quality { size: [96, 64], samples: 1, shadow_size: 32, ..Default::default() };
    let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
    for view in [&on, &off, &none] {
        renderer.load(&gpu, &scene, view)?;
    }
    renderer.finish_loading();
    let mut draw = |view: &View| -> Result<usize> {
        renderer.draw(&gpu, &mut Graph::new(&gpu, 0)?, &scene, view)?.0.wait(&gpu)?;
        Ok(renderer.ray_meshes())
    };
    assert_eq!(draw(&on)?, 1);
    assert_eq!(draw(&off)?, 0);
    assert_eq!(draw(&on)?, 1);
    for _ in 0..60 {
        draw(&none)?;
    }
    assert_eq!(draw(&none)?, 0);
    Ok(())
}

/// The closed room of `tests/all/ray_probes.rs`, as boxes with a middle and half a size.
type Block = [[f32; 3]; 2];

fn put(scene: &mut Scene, [at, half]: Block, paint: &Material) -> Result<crate::NodeId> {
    let place = Transform3D { origin: at.into(), ..Transform3D::IDENTITY };
    let id = scene.add(Node::from(library::cuboid(Vec3::from(half) * 2.)?).at(place).material(paint.clone()));
    scene[id].layers = 2;
    Ok(id)
}

/// How many faces of the boxes go through this place.
fn faces(blocks: &[Block], place: [f64; 3]) -> usize {
    let near = |[at, half]: &Block| {
        let out: [f64; 3] = std::array::from_fn(|i| (place[i] - f64::from(at[i])).abs() - f64::from(half[i]));
        if out.iter().all(|d| *d < 2e-4) { out.iter().filter(|d| d.abs() < 2e-4).count() } else { 0 }
    };
    blocks.iter().map(near).sum()
}

/// A window keeps the rays that meet no change. They must see what a fresh start sees. A card may choose only where a
/// ray ends on an edge, between two faces at the same distance, and it may choose otherwise with other copies around.
#[test]
fn a_kept_ray_differs_from_a_fresh_one_only_where_two_faces_meet() -> Result<()> {
    agentengine_testkit::at_night!();
    let gpu = Gpu::with_rays()?;
    if let Err(fault) = gpu.can_trace() {
        eprintln!("Skipping the rays of a window. {fault}");
        return Ok(());
    }
    let mut wrong = Vec::new();
    // Points in the middle of their cells look straight at the edges of the room. Moved a little, no ray ends on one.
    for (name, center) in [("even", Vec3::UP), ("odd", Vec3::new(0.0137, 1.0071, -0.0053))] {
        let matte = |r, g, b| {
            let albedo = Color::rgb(r, g, b);
            Material::new(library::Standard { albedo, metallic_specular: 0., ..Default::default() })
        };
        let (white, paint) = (matte(0.86, 0.86, 0.86), matte(0.85, 0.35, 0.15));
        let mut scene = Scene::new();
        let mut blocks: Vec<Block> = vec![
            [[0., -0.1, 0.], [2.2, 0.1, 1.2]],
            [[0., 2.1, 0.], [2.2, 0.1, 1.2]],
            [[0., 1., -1.1], [2.2, 1., 0.1]],
            [[0., 1., 1.1], [2.2, 1., 0.1]],
            [[-2.1, 1., 0.], [0.1, 1., 1.]],
            [[2.1, 1., 0.], [0.1, 1., 1.]],
        ];
        for block in &blocks {
            put(&mut scene, *block, &white)?;
        }
        let (door, mover) = (blocks.len(), blocks.len() + 1);
        blocks.extend([[[0., 1., 0.], [0.06, 1.05, 1.05]], [[20., 1., 0.], [0.15; 3]]]);
        let mut ids = Vec::new();
        for block in &blocks[door..] {
            ids.push(put(&mut scene, *block, &paint)?);
            scene.set_probe_mover(ids[ids.len() - 1], true);
        }
        let grid = ProbeGrid { center, size: Vec3::new(4., 2., 2.), spacing: 1. };
        let mut view = View { layers: 1, ..Default::default() };
        view.environment.probes = Some(Arc::new(Probes { grids: vec![grid], layers: 2, ..Default::default() }));
        view.environment.rays = Some(Rays { probes: true, ..Default::default() });
        let start = |scene: &Scene| -> Result<Renderer> {
            let quality = Quality { size: [96, 64], samples: 1, shadow_size: 32, ..Default::default() };
            let mut renderer = Renderer::new(&gpu, "no folder", quality)?;
            renderer.load(&gpu, scene, &view)?;
            renderer.finish_loading();
            renderer.draw(&gpu, &mut Graph::new(&gpu, 0)?, scene, &view)?.0.wait(&gpu)?;
            Ok(renderer)
        };
        let mut window = start(&scene)?;
        window.wait_for_probes(false);
        let mut check = |scene: &Scene, blocks: &[Block], step: &str| -> Result<()> {
            window.draw(&gpu, &mut Graph::new(&gpu, 0)?, scene, &view)?.0.wait(&gpu)?;
            let fresh = start(scene)?;
            let report = window.probes().unwrap();
            assert!(report.ray_revision.is_some(), "{:?}", report.ray_fault);
            let a = words(&gpu, window.probe_words().unwrap().1)?;
            let b = words(&gpu, fresh.probe_words().unwrap().1)?;
            let (mut count, mut bad, mut told) = (0, 0, String::new());
            for (i, (kept, new)) in a.iter().zip(&b).enumerate().filter(|(_, (a, b))| a != b) {
                let (x, y) = (i % 1536, i / 1536);
                let point = report.probes[y / 16 * 16 + x / 96].at;
                let far = f64::from(new[3].abs());
                let way = direction(x, y);
                let end = [point.x, point.y, point.z].map(f64::from);
                let end = std::array::from_fn(|i| end[i] + way[i] * far);
                let meet = faces(blocks, end);
                let same = f64::from((kept[3].abs() - new[3].abs()).abs()) <= 1e-4 * far.max(1.);
                count += 1;
                if name == "odd" || !same || meet < 2 {
                    bad += 1;
                    if bad <= 4 {
                        told += &format!(
                            "\n  {point:?} along {way:.3?} kept {kept:?}, fresh {new:?}, {meet} faces at {end:.4?}"
                        );
                    }
                }
            }
            eprintln!(
                "{name}, {step}: {count} of {} rays differ, traced {:?}",
                report.points * 1536,
                report.ray_traced
            );
            if bad > 0 {
                wrong.push(format!("{name}, {step}: {count} rays differ, {bad} without a reason{told}"));
            }
            Ok(())
        };
        for (x, z) in [(21., 0.), (900., 4.), (1.2, 0.2), (1.1, 0.2), (-1.1, 0.2), (-1.2, 0.1)] {
            blocks[mover][0] = [x, 1., z];
            scene[ids[1]].transform.origin = blocks[mover][0].into();
            check(&scene, &blocks, &format!("at {x}, {z}"))?;
        }
        scene.remove(ids[1]);
        blocks.truncate(mover);
        check(&scene, &blocks, "gone")?;
        for i in 0..30 {
            blocks.push([[1.2, 0.3 + 0.05 * i as f32, 0.3], [0.025; 3]]);
            let id = put(&mut scene, blocks[blocks.len() - 1], &paint)?;
            scene.set_probe_mover(id, true);
        }
        check(&scene, &blocks, "thirty more")?;
        paint.edit::<library::Standard>(|p| p.emission = Color::rgb(0.2, 0.4, 0.1))?;
        check(&scene, &blocks, "another paint")?;
        blocks[door][0][2] = 1.2;
        scene[ids[0]].transform.origin.z = 1.2;
        check(&scene, &blocks, "an open door")?;
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}
