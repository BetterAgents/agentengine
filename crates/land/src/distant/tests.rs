use super::*;
use crate::tile::{Grid, Sources};
use crate::{Bank, Landform, Layer, Terrain, TerrainTile};
use agentengine_core::{Quat, Transform3D};
use agentengine_world::Entity;
use std::sync::Arc;

fn placed(field: Field, place: Transform3D) -> Ground {
    Ground {
        entity: Entity::from_bits(1),
        place,
        back: place.affine_inverse(),
        hash: 0,
        field: Arc::new(field),
        solid: true,
    }
}

fn flat(w: u32, h: u32) -> Ground {
    let count = ((w + 1) * (h + 1)) as usize;
    let field = Field {
        size: Vec2::new(w as f32, h as f32),
        columns: w,
        rows: h,
        heights: vec![0.; count],
        paint: vec![[0; 4]; count],
        low: 0.,
        high: 0.,
        tile: None,
    };
    placed(field, Transform3D::IDENTITY)
}

#[test]
fn the_last_row_and_column_and_all_four_sides_face_out() {
    let land = flat(64, 32);
    let look = TerrainLook::default();
    let mesh = ground(&land, &look, 10).unwrap();
    assert_eq!(mesh, ground(&land, &look, 10).unwrap());
    assert_eq!(mesh.edge, 0.);
    let (w, h) = (8, 5);
    let n = w * h;
    assert_eq!(mesh.positions[n - 1], Vec3::new(32., 0., 16.));
    assert_eq!(mesh.positions[n - 2], Vec3::new(28., 0., 16.));
    assert_eq!(mesh.positions[n - 1 - w], Vec3::new(32., 0., 14.));
    assert_eq!(mesh.positions.len(), mesh.normals.len());
    assert_eq!(mesh.positions.len(), mesh.colors.len());
    assert!(mesh.normals[..n].iter().all(|&v| v == Vec3::UP));
    assert!(mesh.colors.iter().all(|v| v[3] == 255));
    assert_eq!(mesh.indices.len(), 6 * ((w - 1) * (h - 1) + 2 * (w + h - 2)));
    assert_eq!(mesh.indices[..6], [0, 1, 8, 1, 9, 8]);
    for triangle in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [0, 1, 2].map(|i| mesh.positions[triangle[i] as usize]);
        let front = (c - a).cross(b - a).normalized();
        for &i in triangle {
            assert_eq!(mesh.normals[i as usize], front);
        }
        if front != Vec3::UP {
            assert!(front.dot(a) > 0.);
        }
    }
    let coarse = ground(&land, &look, MOST).unwrap();
    assert_eq!(coarse.indices.len(), 6 * 5);
    assert_eq!(coarse.positions[3], mesh.positions[n - 1]);
}

fn tile(x: i32, z: i32, kind: Landform) -> Ground {
    let origin = Vec2::new(13.25, -9.5);
    let at = Vec3::new(origin.x + (x as f32 + 0.5) * 32., -5., origin.y + (z as f32 + 0.5) * 32.);
    let place = Transform3D::IDENTITY.translated(at);
    let terrain = Terrain { size: Vec2::splat(32.), kind, seed: 79, width: 17., rough: 0., ..Terrain::default() };
    let grid = Grid::new(&terrain, TerrainTile { origin }, place).unwrap();
    let field = grid.field(&terrain, None, &Sources::default().for_grid(grid, &terrain)).unwrap();
    placed(field, place)
}

#[test]
fn neighbours_share_normals_and_tints_at_every_common_corner() {
    for kind in [Landform::Flat, Landform::Hills] {
        let a = tile(-2, 3, kind);
        for (b, east) in [(tile(-1, 3, kind), true), (tile(-2, 4, kind), false)] {
            let look = TerrainLook::default();
            let fine = ground(&a, &look, 4).unwrap();
            assert_eq!(fine.edge == 0., kind == Landform::Flat);
            for step in [4, 8, 16] {
                let other = ground(&b, &look, step).unwrap();
                let n = 32 / step;
                for i in 0..=n {
                    let t = i * step / 4;
                    let (l, r) = if east { (9 * t + 8, i * (n + 1)) } else { (72 + t, i) };
                    let (l, r) = (l as usize, r as usize);
                    assert_eq!(a.place * fine.positions[l], b.place * other.positions[r]);
                    let (x, z) = if east { (32, i * step) } else { (i * step, 32) };
                    assert_eq!(fine.normals[l], a.field.corner_normal(x, z));
                    assert_eq!(fine.normals[l], other.normals[r]);
                    assert!(fine.normals[l].is_normalized());
                    assert_eq!(fine.colors[l], other.colors[r]);
                }
                assert!(
                    other.positions[((n + 1) * (n + 1)) as usize..]
                        .chunks_exact(2)
                        .all(|side| side[1].y < b.field.low && side[0].y >= b.field.low)
                );
            }
        }
    }
}

#[test]
fn the_coarse_skirt_reaches_below_a_valley_on_the_finer_edge() {
    let mut land = flat(32, 32);
    Arc::make_mut(&mut land.field).heights[4] = -9.25;
    let look = TerrainLook::default();
    let fine = ground(&land, &look, 4).unwrap();
    let coarse = ground(&land, &look, 16).unwrap();
    assert_eq!(fine.positions[1].y, -9.25);
    assert_eq!(coarse.positions[1].y, 0.);
    assert_eq!(coarse.edge, 9.25);
    assert!(coarse.positions.iter().any(|p| p.z == -16. && p.y < fine.positions[1].y));
    assert_eq!(ground(&land, &look, 1).unwrap().edge, 0.);
}

#[test]
fn the_largest_error_can_be_between_original_corners() {
    // The first diagonal meets a vertical edge at its midpoint. Every original
    // corner is on the coarse triangles, yet the two surfaces differ by a metre.
    let mut land = flat(2, 1);
    Arc::make_mut(&mut land.field).heights = vec![0., 0., 0., 0., 2., 4.];
    let look = TerrainLook::default();
    assert_eq!(ground(&land, &look, 2).unwrap().edge, 1.);
    // Here the maximum is at the crossing of two diagonals.
    let mut land = flat(3, 1);
    Arc::make_mut(&mut land.field).heights = vec![0., 0., 1., 0., 0., 2., 2., 3.];
    assert_eq!(land.field.height(0., 0.), Some(1.5));
    assert_eq!(ground(&land, &look, 3).unwrap().edge, 1.5);
}

#[test]
fn measured_triangle_errors_are_bounded_even_in_the_short_last_cells() {
    let mut land = flat(10, 7);
    for (i, y) in Arc::make_mut(&mut land.field).heights.iter_mut().enumerate() {
        *y = ((i * i + i * 7) % 23) as f32 - 11.;
    }
    for stride in [2, 3, 4] {
        let mesh = ground(&land, &TerrainLook::default(), stride).unwrap();
        let mut measured = 0_f64;
        for face in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| mesh.positions[face[i] as usize]);
            if (c - a).cross(b - a).y == 0. {
                continue;
            }
            // Twelve subdivisions include every fine corner and edge crossing here.
            for i in 0..=12 {
                for j in 0..=12 - i {
                    let p = a * f64::from(12 - i - j) + b * f64::from(i) + c * f64::from(j);
                    let y = land.field.height(p.x() / 12., p.z() / 12.).unwrap();
                    measured = measured.max((p.y() / 12. - y).abs());
                }
            }
        }
        assert!((f64::from(mesh.edge) - measured).abs() < 2e-6);
        assert!(f64::from(mesh.edge) + 1e-12 >= measured);
    }
}

#[test]
fn a_plane_with_fractional_spacing_includes_the_shift_of_rounded_vertices() {
    let mut land = flat(3, 2);
    let field = Arc::make_mut(&mut land.field);
    field.size.x = 10.;
    for row in field.heights.chunks_exact_mut(4) {
        row.copy_from_slice(&[0., 10_000., 20_000., 30_000.]);
    }
    let mesh = ground(&land, &TerrainLook::default(), 2).unwrap();
    let p = mesh.positions[1];
    let measured = (p.y() - land.field.height(p.x(), p.z()).unwrap()).abs();
    assert!(measured > 0. && measured <= f64::from(mesh.edge) + 1e-10);
    assert!(mesh.edge < 0.001);
}

#[test]
fn paint_overrides_slopes_and_a_bank_uses_world_height() {
    let mut land = flat(16, 4);
    land.place.origin.y = -10.;
    land.back = land.place.inverse();
    let field = Arc::make_mut(&mut land.field);
    field.heights[5] = 8.;
    field.heights[9] = 8.;
    field.paint[8][0] = 255;
    field.paint[12][3] = 255;
    let layer = |c| Layer { color: Some(c), second: Some(c), ..Layer::default() };
    let mut look = TerrainLook {
        ground: layer(Color::WHITE),
        path: layer(Color::rgb(1., 0., 0.)),
        cliff: layer(Color::rgb(0., 1., 0.)),
        peak: layer(Color::rgb(0., 0., 1.)),
        shore: layer(Color::BLACK),
        shore_to: Some(-3.),
        ..TerrainLook::default()
    };
    let mesh = ground(&land, &look, 4).unwrap();
    assert_eq!(mesh.colors[..4], [[255; 4], [0, 255, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255]]);
    look.bank = Some(Bank::default());
    assert_eq!(ground(&land, &look, 4).unwrap().colors[0], [0, 0, 0, 255]);
    look.shore = layer(Color::WHITE);
    let wet = ground(&land, &look, 4).unwrap().colors[0];
    assert_eq!(wet, [209, 209, 209, 255]);
}

#[test]
fn malformed_input_has_a_fix_before_indexing_or_allocating() {
    let look = TerrainLook::default();
    let land = flat(8, 8);
    for stride in [0, MOST + 1, u32::MAX] {
        assert!(!ground(&land, &look, stride).unwrap_err().fix.is_empty());
    }
    let check = |mut land: Ground, change: fn(&mut Field)| {
        change(Arc::make_mut(&mut land.field));
        let fault = ground(&land, &look, 4).unwrap_err();
        assert!(!fault.cause.is_empty() && !fault.fix.is_empty());
    };
    check(land.clone(), |f| f.columns = 0);
    check(land.clone(), |f| f.rows = u32::MAX);
    check(land.clone(), |f| f.size.x = f32::INFINITY);
    check(land.clone(), |f| f.heights[1] = f32::NAN);
    check(land.clone(), |f| f.heights.truncate(8));
    check(land.clone(), |f| f.paint.clear());
    check(tile(1, -1, Landform::Flat), |f| {
        f.rows = 64;
        f.heights.resize(33 * 65, 0.);
        f.paint.resize(33 * 65, [0; 4]);
    });
    let look = TerrainLook { steep: [32., f32::NAN], ..look };
    assert!(ground(&land, &look, 4).unwrap_err().cause.contains("steep"));
}

#[test]
fn thinning_an_existing_scatter_is_nested_and_independent_of_order() {
    let mut all: Vec<_> = (0..1024)
        .map(|i| Thing {
            at: Vec3::new((i % 32) as f32, 0., (i / 32) as f32),
            rotation: Quat::IDENTITY,
            size: 1.,
            kind: 3,
            chance: [0.2, 0.8],
        })
        .collect();
    let selected = |all: &[Thing], density| all.iter().filter(|t| keep(t, density)).copied().collect::<Vec<_>>();
    assert!(selected(&all, 0.).is_empty());
    assert!(selected(&all, f32::NAN).is_empty());
    assert_eq!(selected(&all, 1.), all);
    let few = selected(&all, 0.25);
    let many = selected(&all, 0.75);
    assert!((200..310).contains(&few.len()) && (710..820).contains(&many.len()));
    assert_eq!(selected(&many, 0.25), few);
    for &thing in &all {
        let raised = Thing { at: thing.at + Vec3::UP, size: 2., ..thing };
        assert_eq!(keep(&thing, 0.25), keep(&raised, 0.25));
    }
    all.reverse();
    let mut reversed = selected(&all, 0.25);
    reversed.reverse();
    assert_eq!(reversed, few);
}
