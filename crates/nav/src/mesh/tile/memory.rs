//! Count retained buffers at their allocated capacity. No clock or large world needed.
use super::*;
use crate::mesh::Tiles;
use crate::{NavMap, NavMesh, NavSettings, Piece};
use agentengine_core::{Aabb, Basis, Transform3D, math::real};

fn heap<T>(values: &Vec<T>) -> usize {
    values.capacity() * size_of::<T>()
}

fn connections(links: &Links) -> usize {
    size_of::<Links>()
        + 2 * size_of::<usize>()
        + heap(&links.portals)
        + heap(&links.portal_first)
        + heap(&links.walls)
        + heap(&links.wall_first)
        + heap(&links.thin)
}

fn storage(tile: &Tile) -> usize {
    size_of::<Tile>()
        + size_of::<Geometry>()
        + 2 * size_of::<usize>()
        + connections(&tile.links)
        + heap(&tile.corners)
        + heap(&tile.polys)
        + heap(&tile.inner)
        + heap(&tile.solid)
        + heap(&tile.gates)
        + tile.heights.storage()
        + heap(&tile.flat)
        + heap(&tile.thin)
        + heap(&tile.thin_of)
}

fn patch(x: i32, z: i32, side: i32) -> (Vec<(String, Piece)>, usize) {
    let centre = Vec3::new((x + side / 2) as f32, 0., (z + side / 2) as f32);
    let height = |x: i32, z: i32| (3. * real::sin(f64::from(x) * 0.08) + 2. * real::sin(f64::from(z) * 0.15)) as f32;
    let heights: Vec<_> = (z..=z + side).flat_map(|j| (x..=x + side).map(move |i| height(i, j))).collect();
    let mut sources = heap(&heights);
    let field =
        Piece::heights(Transform3D::new(Basis::IDENTITY, centre), Vec2::splat(side as f32), side as u32 + 1, heights);
    sources += size_of_val(field.grid.as_deref().unwrap()) + 2 * size_of::<usize>();
    let mut pieces = vec![("land".to_owned(), field)];
    for j in (z..z + side).filter(|v| v.rem_euclid(8) == 4) {
        for i in (x..x + side).filter(|v| v.rem_euclid(8) == 4) {
            let foot = Vec3::new(i as f32, height(i, j) - 1., j as f32);
            pieces.push((format!("{i} {j}"), Piece::block(Aabb::new(foot, Vec3::new(0.4, 5., 0.4)))));
        }
    }
    // Allow room for the name and the tree entry in addition to all the piece buffers.
    sources +=
        pieces.iter().map(|(_, p)| heap(&p.vertices) + heap(&p.triangles) + size_of::<Piece>() + 128).sum::<usize>();
    (pieces, sources)
}

fn check(mesh: &NavMesh, extra: usize) {
    let samples: usize = mesh.tiles.iter().map(|tile| tile.heights.storage()).sum();
    let tiles: usize = mesh.tiles.iter().map(storage).sum();
    let index = size_of::<NavMesh>()
        + size_of_val(mesh.index.as_ref())
        + size_of_val(mesh.pieces.as_ref())
        + size_of_val(mesh.links.as_ref())
        + 6 * size_of::<usize>()
        + heap(&mesh.index.first)
        + heap(&mesh.index.doors)
        + heap(&mesh.index.tile_of)
        + heap(&mesh.index.island)
        + heap(&mesh.index.thin);
    let per_km = |bytes: usize| bytes * 1_000_000 / (128 * 128);
    // A hundred tiles at the default 20 cm resolution, with holes around 256 posts.
    assert_eq!(mesh.tile_count(), 100);
    assert!(mesh.polygon_count() > 500 && samples > 0);
    let total = per_km(tiles + index + extra);
    println!("{total} bytes per km², {} in heights and {} in tiles", per_km(samples), per_km(tiles));
    assert!(
        total < 150_000_000,
        "{total} bytes per km², {} in heights and {} in tiles",
        per_km(samples),
        per_km(tiles)
    );
}

#[test]
fn rolling_ground_in_metre_squares_stays_below_150_mb_per_square_kilometre() {
    let (pieces, sources) = patch(0, 0, 128);
    let mesh = NavMesh::build(NavSettings::default(), pieces).unwrap();
    check(&mesh, sources);
}

#[test]
fn four_worker_batches_share_their_geometry_and_fit_the_same_budget() {
    let cells = [[0, 0], [0, 1], [1, 1], [1, 0]];
    let map = NavMap::new(NavSettings::default(), 64., cells).unwrap();
    let mut mesh = map.mesh();
    let mut extra = 0;
    let mut original = BTreeMap::new();
    for [x, z] in cells {
        // Two metres on each side cover the input margin of the outer tiles.
        let (pieces, sources) = patch(x * 64 - 2, z * 64 - 2, 68);
        let ready = map.prepare([x, z], pieces, BTreeMap::new()).unwrap();
        let mut alone = map.mesh();
        alone.install(&ready).unwrap();
        original.extend(alone.tiles.iter().map(|t| (t.at, t.clone())));
        // Include the worker's tile table and room for its batch, cache and map entries.
        extra += sources + ready.tile_count() * size_of::<Tile>() + 1024;
        mesh.install(&ready).unwrap();
    }
    for tile in mesh.tiles.iter() {
        let before = &original[&tile.at];
        assert!(Arc::ptr_eq(&before.geometry, &tile.geometry));
        if !Arc::ptr_eq(&before.links, &tile.links) {
            extra += connections(&before.links);
        }
    }
    let copy = mesh.clone();
    let (Tiles::Rows(rows), Tiles::Rows(shared)) = (&mesh.tiles, &copy.tiles) else { panic!("a map has rows") };
    assert!(Arc::ptr_eq(rows, shared));
    check(&mesh, extra + rows.storage());
    for cell in cells {
        assert!(mesh.uninstall(cell));
    }
    assert_eq!(mesh.index.tile_of.capacity(), 0);
    assert_eq!(mesh.tile_count(), 0);
    assert_eq!(copy.tile_count(), 100);
}
