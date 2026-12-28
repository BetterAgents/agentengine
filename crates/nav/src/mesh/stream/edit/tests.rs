use super::*;
use crate::{NavMap, NavSettings};
use agentengine_core::{Aabb, Vec3};
use agentengine_reflect::{Reader, load_with, save, state_hash};

fn at(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0., z)
}

fn floor() -> Piece {
    Piece::block(Aabb::new(Vec3::new(-52., -1., -4.), Vec3::new(104., 1., 56.)))
}

fn wall(x: f32) -> Piece {
    Piece::block(Aabb::new(at(x, 3.), Vec3::new(2., 3., 6.)))
}

fn map(cells: impl IntoIterator<Item = Cell>) -> Arc<NavMap> {
    let settings = NavSettings { cell: Some(0.25), ..Default::default() };
    Arc::new(NavMap::new(settings, 48., cells).unwrap())
}

/// Loading the inputs builds every edited rectangle without the previous tiles.
fn check(mesh: &NavMesh, map: &Arc<NavMap>, start: Vec3, goal: Vec3) {
    let bytes = save(mesh);
    let (fresh, notes): (NavMesh, _) = load_with(&bytes, Reader::tolerant().give(map.clone())).unwrap();
    assert!(notes.is_empty());
    assert_eq!(save(&fresh), bytes);
    assert_eq!(state_hash(mesh), state_hash(&fresh));
    assert_eq!(mesh.areas, fresh.areas);
    assert_eq!(mesh.tile_count(), fresh.tile_count());
    for (tile, rebuilt) in mesh.tiles.iter().zip(fresh.tiles.iter()) {
        assert_eq!(tile.geometry, rebuilt.geometry);
        assert_eq!(tile.areas, rebuilt.areas);
        assert_eq!(tile.joined, rebuilt.joined);
        assert_eq!(tile.links.portals, rebuilt.links.portals);
        assert_eq!(tile.links.portal_first, rebuilt.links.portal_first);
        assert_eq!(tile.links.thin, rebuilt.links.thin);
        for i in 0..tile.polys.len() {
            assert_eq!(tile.walls_of(i), rebuilt.walls_of(i));
        }
    }
    assert_eq!(mesh.index.first, fresh.index.first);
    assert_eq!(mesh.index.doors, fresh.index.doors);
    assert_eq!(mesh.index.tile_of, fresh.index.tile_of);
    assert_eq!(mesh.index.island, fresh.index.island);
    assert_eq!(mesh.index.thin, fresh.index.thin);
    assert_eq!(mesh.index.joints, fresh.index.joints);
    assert_eq!(mesh.path(start, goal), fresh.path(start, goal));
    assert_eq!(mesh.path(goal, start), fresh.path(goal, start));
}

#[test]
fn a_local_edit_keeps_other_edits_and_restores_uncovered_tiles() {
    let map = map([[0, 0]]);
    let ready = map.prepare([0, 0], [("floor", floor()), ("door", wall(37.))], BTreeMap::new()).unwrap();
    let mut mesh = map.mesh();
    mesh.stream("plain", &map, [(&ready, 9)]).unwrap();
    let edit = |mesh: &mut NavMesh, changes: &[(&str, Option<f32>)], hide| {
        let changes = changes.iter().map(|(name, x)| (name.to_string(), x.map(wall))).collect();
        let removed = if hide { BTreeSet::from(["door".into()]) } else { BTreeSet::new() };
        mesh.edit_stream(changes, removed, BTreeMap::new(), BTreeMap::new()).unwrap();
        check(mesh, &map, at(2., 5.), at(45., 5.));
    };
    edit(&mut mesh, &[("first", Some(5.))], false);
    let first = mesh.tiles[0].clone();
    assert!(!Arc::ptr_eq(&first.geometry, &ready.0.tiles[0].geometry));
    edit(&mut mesh, &[("second", Some(21.))], false);
    let second = mesh.tiles[1].geometry.clone();
    assert!(Arc::ptr_eq(&first.geometry, &mesh.tiles[0].geometry));
    assert!(!Arc::ptr_eq(&second, &ready.0.tiles[1].geometry));
    let seam = mesh.tiles[0].links.clone();
    edit(&mut mesh, &[], true);
    assert!(Arc::ptr_eq(&first.geometry, &mesh.tiles[0].geometry));
    assert!(Arc::ptr_eq(&seam, &mesh.tiles[0].links));
    assert!(Arc::ptr_eq(&second, &mesh.tiles[1].geometry));
    assert!(!Arc::ptr_eq(&ready.0.tiles[2].geometry, &mesh.tiles[2].geometry));
    edit(&mut mesh, &[], false);
    assert!(Arc::ptr_eq(&second, &mesh.tiles[1].geometry));
    assert!(Arc::ptr_eq(&ready.0.tiles[2].geometry, &mesh.tiles[2].geometry));
    // Move into an existing edit, then uncover just that part of the ground.
    edit(&mut mesh, &[("second", Some(6.))], false);
    assert!(Arc::ptr_eq(&ready.0.tiles[1].geometry, &mesh.tiles[1].geometry));
    assert_ne!(first.geometry, mesh.tiles[0].geometry);
    edit(&mut mesh, &[("second", None)], false);
    assert_eq!(first.geometry, mesh.tiles[0].geometry);
    // A different worker input invalidates the previous rectangle, even with the same edits.
    let next = map.prepare([0, 0], [("floor", floor()), ("door", wall(20.))], BTreeMap::new()).unwrap();
    mesh.install(&next).unwrap();
    assert!(Arc::ptr_eq(&next.0.tiles[1].geometry, &mesh.tiles[1].geometry));
    check(&mesh, &map, at(2., 5.), at(45., 5.));
}

#[test]
fn a_replacement_crosses_a_cell_edge_and_changes_local_area_numbers() {
    let cells = [[-1, 0], [0, 0]];
    let map = map(cells);
    let [a, b] = cells.map(|cell| {
        map.prepare(cell, [("floor", floor().area("stone")), ("door", wall(-1.))], BTreeMap::new()).unwrap()
    });
    let (start, goal) = (at(-44., 6.), at(44., 6.));
    let mut mesh = map.mesh();
    mesh.stream("plain", &map, [(&a, 9), (&b, 2)]).unwrap();
    let surface = Piece::block(Aabb::new(Vec3::new(35., -1., 1.), Vec3::new(6., 1., 12.))).area("sand");
    let hole = Piece::zone(Aabb::new(at(4., 20.), Vec3::splat(5.)), "blocked");
    let edits = [("surface".into(), Some(surface)), ("door".into(), Some(wall(-40.))), ("hole".into(), Some(hole))];
    let costs = BTreeMap::from([("sand".into(), 8.)]);
    let link = Link::new(at(-3., 5.), at(3., 5.)).wait();
    mesh.edit_stream(edits.into(), BTreeSet::new(), [("pass".into(), Some(link))].into(), costs.clone()).unwrap();
    // Both the hole and the sand lie beyond the current prefix. Only the sand gets
    // a new number when the brick enters or leaves the cell.
    let hole = mesh.stream.as_ref().unwrap().ground(&b).0[3].geometry.clone();
    assert!(!Arc::ptr_eq(&hole, &b.0.tiles[3].geometry));
    for x in [Some(17.), Some(-1.), Some(-21.), None] {
        let piece = x.map(|x| wall(x).area("brick"));
        mesh.edit_stream([("door".into(), piece)].into(), BTreeSet::new(), BTreeMap::new(), costs.clone()).unwrap();
        mesh.install(&b).unwrap();
        check(&mesh, &map, start, goal);
        let tile = mesh.tiles.iter().find(|t| t.at == (0, 1)).unwrap();
        assert!(Arc::ptr_eq(&hole, &tile.geometry));
        let sand = mesh.tiles.iter().find(|t| t.at == (2, 0)).unwrap();
        assert!((0..sand.polys.len()).any(|i| mesh.areas[sand.area(i)] == "sand"));
        assert!(mesh.path(start, goal).is_ok());
        mesh.install_prefix(&b, 2).unwrap();
    }
}

#[test]
fn too_many_areas_across_cells_discards_the_whole_patch() {
    let map = map([[-1, 0], [0, 0]]);
    let names = (0..249).map(|i| (i.to_string(), Piece::default().area(&i.to_string())));
    let a = map.prepare([-1, 0], names.chain([("floor".into(), floor())]), BTreeMap::new()).unwrap();
    let b = map.prepare([0, 0], [("floor", floor())], BTreeMap::new()).unwrap();
    let mut mesh = map.mesh();
    mesh.stream("plain", &map, [(&a, 9), (&b, 9)]).unwrap();
    let left = |x| ("left".into(), Some(wall(x).area("stone")));
    mesh.edit_stream([left(-40.)].into(), BTreeSet::new(), BTreeMap::new(), BTreeMap::new()).unwrap();
    let before = mesh.clone();
    let changes = [left(-20.), ("right".into(), Some(wall(22.).area("brick")))];
    let fault = mesh.edit_stream(changes.into(), BTreeSet::new(), BTreeMap::new(), BTreeMap::new()).unwrap_err();
    assert!(fault.cause.contains("251 areas"));
    assert_eq!(save(&mesh), save(&before));
    assert_eq!(state_hash(&mesh), state_hash(&before));
    assert!(Arc::ptr_eq(&mesh.tiles[0].geometry, &before.tiles[0].geometry));
    assert!(Arc::ptr_eq(&mesh.index, &before.index));
}
