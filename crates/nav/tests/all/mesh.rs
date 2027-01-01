//! Meshes against known answers.
use agentengine_core::{Aabb, Basis, Transform3D, Vec2, Vec3};
use agentengine_nav::*;
use agentengine_reflect::{Reader, copy_with, load, save, state_hash, write};
use agentengine_world::Random;

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}
/// A flat rectangle at some height, from corner to corner.
fn floor(x0: f32, z0: f32, x1: f32, z1: f32, y: f32) -> Piece {
    ramp(x0, z0, x1, z1, y, y)
}
/// One that rises along X.
fn ramp(x0: f32, z0: f32, x1: f32, z1: f32, y0: f32, y1: f32) -> Piece {
    Piece::triangles(&[v(x0, y0, z0), v(x0, y0, z1), v(x1, y1, z1), v(x1, y1, z0)], &[0, 1, 2, 0, 2, 3])
}
fn block(x0: f32, y0: f32, z0: f32, x1: f32, y1: f32, z1: f32) -> Piece {
    Piece::block(Aabb::new(v(x0, y0, z0), v(x1 - x0, y1 - y0, z1 - z0)))
}
fn build<const N: usize>(pieces: [(&str, Piece); N]) -> NavMesh {
    NavMesh::build(NavSettings::default(), pieces).unwrap()
}
fn near(a: f64, b: f64, error: f64) {
    assert!((a - b).abs() <= error, "{a} is not {b}");
}

#[test]
fn an_empty_floor_is_one_straight_line() {
    let mesh = build([("floor", floor(0., 0., 40., 40., 1.5))]);
    let path = mesh.path(v(2., 1.5, 3.), v(37., 1.5, 38.)).unwrap();
    assert_eq!(path.stops.len(), 2);
    assert_eq!(path.stops[1].at, v(37., 1.5, 38.));
    // The edge of the floor is a ledge, and the middle of a walker stays away from it.
    let edge = mesh.nearest(v(20., 1.5, 0.)).unwrap();
    near(edge.z(), 0.4, 0.11);
    assert_eq!(edge.y, 1.5);
    // A map of it: the whole floor without what is too near to its edge, and lines around it.
    let area = |shape: &Vec<Vec3>| {
        let next = |i: usize| shape[(i + 1) % shape.len()];
        (0..shape.len()).map(|i| (shape[i].x * next(i).z - next(i).x * shape[i].z) * 0.5).sum::<f32>().abs()
    };
    near(mesh.shapes().iter().map(area).sum::<f32>().into(), 39.2 * 39.2, 20.);
    near(mesh.edges().iter().map(|[from, to]| from.distance_to(*to)).sum::<f64>(), 4. * 39.2, 2.);
}

#[test]
fn a_way_around_a_wall_is_as_short_as_it_can_be() {
    let mesh = build([("floor", floor(0., 0., 30., 30., 0.)), ("wall", block(14., 0., 0., 15., 3., 20.))]);
    let (from, to) = (v(5., 0., 5.), v(25., 0., 5.));
    let path = mesh.path(from, to).unwrap();
    let corners = [v(13.6, 0., 20.4), v(15.4, 0., 20.4)];
    let best = from.distance_to(corners[0]) + corners[0].distance_to(corners[1]) + corners[1].distance_to(to);
    near(path.length(), best, 0.5);
    assert_eq!(path.stops.len(), 4);
    let hit = mesh.ray(from, to).unwrap();
    near(hit.at.x(), 13.6, 0.21);
    assert!(hit.normal.is_equal_approx(v(-1., 0., 0.)), "{hit:?}");
    assert_eq!(mesh.ray(from, v(5., 0., 25.)), None);
}

#[test]
fn a_bridge_is_above_the_floor_and_apart_from_it() {
    let mesh = build([
        ("ground", floor(0., 0., 30., 20., 0.)),
        ("up", ramp(2., 9., 10., 11., 0., 3.)),
        ("bridge", floor(10., 9., 20., 11., 3.)),
        ("down", ramp(20., 9., 28., 11., 3., 0.)),
    ]);
    // Below the bridge and above it, at the same place on the map.
    let (below, above) = (v(15., 0., 10.), v(15., 3., 10.));
    near(mesh.nearest(below).unwrap().y(), 0., 1e-3);
    near(mesh.nearest(above).unwrap().y(), 3., 1e-3);
    let across = mesh.path(v(15., 0., 2.), v(15., 0., 18.)).unwrap();
    near(across.length(), 16., 1e-3);
    let up = mesh.path(below, above).unwrap();
    assert!(up.length() > 25. && up.points().any(|p| (0.05..0.5).contains(&p.y)), "{up:?}");
    // The ramp has the height of its triangles, not of its cells.
    near(mesh.nearest(v(6.05, 1.5, 10.)).unwrap().y(), f64::from(4.05f32) * 3. / 8., 0.01);
}

#[test]
fn slopes_and_steps_have_a_limit() {
    let hill = |rise: f32| {
        build([
            ("low", floor(0., 0., 10., 6., 0.)),
            ("hill", ramp(10., 0., 20., 6., 0., rise)),
            ("high", floor(20., 0., 30., 6., rise)),
        ])
    };
    let way = |mesh: &NavMesh, y: f32| mesh.reachable(v(2., 0., 3.), v(28., y, 3.));
    assert_eq!(way(&hill(9.5), 9.5), Ok(()));
    assert_eq!(way(&hill(11.), 11.), Err(NoPath::Islands));
    let step = |y: f32| build([("low", floor(0., 0., 10., 6., 0.)), ("high", block(10., -1., 0., 30., y, 6.))]);
    assert_eq!(way(&step(0.39), 0.39), Ok(()));
    assert_eq!(way(&step(0.5), 0.5), Err(NoPath::Islands));
    // Stairs of 30 steps.
    let mut stairs =
        vec![("low".to_owned(), floor(0., 0., 10., 6., 0.)), ("top".to_owned(), floor(19., 0., 30., 6., 6.))];
    stairs.extend((0..30).map(|i| {
        let x = 10. + i as f32 * 0.3;
        (format!("step {i}"), block(x, 0., 0., x + 0.3, (i + 1) as f32 * 0.2, 6.))
    }));
    assert_eq!(way(&NavMesh::build(NavSettings::default(), stairs).unwrap(), 6.), Ok(()));
}

#[test]
fn a_gap_has_to_be_as_wide_as_the_walker() {
    let gap = |width: f32, at: f32| {
        build([
            ("floor", floor(0., 0., 20., 20., 0.)),
            ("left", block(9., 0., -1., 10., 3., at)),
            ("right", block(9., 0., at + width, 10., 3., 21.)),
        ])
    };
    // The cells are 0.2 wide. Wherever the walls are, a gap a little wider than 0.8 is found.
    for i in 0..10 {
        let at = 9. + i as f32 * 0.037;
        assert_eq!(gap(1.25, at).reachable(v(2., 0., 10.), v(18., 0., 10.)), Ok(()), "at {at}");
        assert_eq!(gap(0.65, at).reachable(v(2., 0., 10.), v(18., 0., 10.)), Err(NoPath::TooNarrow), "at {at}");
    }
    let fault = gap(0.65, 9.).explain(v(2., 0., 10.), v(18., 0., 10.)).unwrap();
    assert!(fault.cause.contains("too narrow for a radius of 0.4"), "{fault}");
}

#[test]
fn a_low_ceiling_is_in_the_way() {
    let under = |height: f32| {
        let mesh = build([("floor", floor(0., 0., 20., 10., 0.)), ("beam", block(8., height, -1., 12., 5., 11.))]);
        mesh.reachable(v(2., 0., 5.), v(18., 0., 5.))
    };
    assert_eq!(under(1.85), Ok(()));
    assert_eq!(under(1.7), Err(NoPath::Islands));
}

#[test]
fn no_path_has_a_reason() {
    let mesh = build([("a", floor(0., 0., 10., 10., 0.)), ("b", floor(15., 0., 25., 10., 0.))]);
    let (a, b) = (v(5., 0., 5.), v(20., 0., 5.));
    assert_eq!(mesh.path(a, b), Err(NoPath::Islands));
    assert_eq!(mesh.path(v(5., 9., 5.), b), Err(NoPath::NoStart));
    assert_eq!(mesh.path(a, v(12.5, 0., 20.)), Err(NoPath::NoGoal));
    let fault = mesh.explain(a, v(12.5, 0., 20.)).unwrap();
    assert!(fault.cause.contains("near the goal (12.5, 0, 20)"), "{fault}");
    assert!(fault.cause.contains("m away at"), "{fault}");
    assert_eq!(mesh.explain(a, v(8., 0., 8.)), None);
    // As near as one can get, to the side of the gap and to a place beside everything.
    let ends = |to| mesh.path_near(a, to).unwrap().points().last().unwrap();
    assert!(ends(b).distance_to(v(9.5, 0., 5.)) < 0.3 && ends(v(12.5, 0., 20.)).distance_to(v(9.5, 0., 9.5)) < 0.3);
    assert!(mesh.path_near(v(5., 9., 5.), b).is_none());
}

#[test]
fn links_lead_where_no_ground_does() {
    let mut mesh = build([("a", floor(0., 0., 10., 10., 0.)), ("b", floor(15., 0., 25., 10., 4.))]);
    let (a, b) = (v(5., 0., 5.), v(20., 4., 5.));
    mesh.put_link("tower ladder", Link::new(v(9., 0., 5.), v(16., 4., 5.)).area("ladder")).unwrap();
    let path = mesh.path(a, b).unwrap();
    let names: Vec<_> = path.stops.iter().map(|stop| stop.link.as_deref()).collect();
    assert_eq!(names, [None, Some("tower ladder"), None, None]);
    assert_eq!(path.stops[2].at, v(16., 4., 5.));
    assert!(mesh.path(b, a).is_ok());
    // For somebody who cannot climb there is no way.
    let costs = Costs::from([("ladder".to_owned(), f32::INFINITY)]);
    assert_eq!(mesh.path_for(a, b, &costs), Err(NoPath::Forbidden));
    assert!(mesh.open_link("tower ladder", false));
    assert_eq!(mesh.path(a, b), Err(NoPath::Islands));
    assert!(mesh.explain(a, b).unwrap().fix.contains("Closed links: `tower ladder`"));
    mesh.put_link("jump", Link::new(v(16., 4., 2.), v(9., 0., 2.)).one_way()).unwrap();
    assert!(mesh.path(b, a).is_ok());
    assert_eq!(mesh.path(a, b), Err(NoPath::Islands));
    let fault = mesh.put_link("wrong", Link::new(a, v(12.5, 9., 5.))).unwrap_err();
    assert!(fault.cause.contains("link `wrong`: no ground near its end at (12.5, 9, 5)"), "{fault}");
    // A link whose ground goes away is told.
    assert!(mesh.problems().is_empty() && mesh.remove("b"));
    assert_eq!(mesh.problems().len(), 2);
}

#[test]
fn ground_from_heights_is_the_same_as_its_triangles_and_small_to_save() {
    const SIDE: u32 = 41;
    // A ridge that is too steep to cross, with a gentle place in the middle.
    let height = |i: u32| if i % SIDE == 20 && (i / SIDE).abs_diff(20) > 3 { 4. } else { (i / SIDE) as f32 * 0.1 };
    let heights: Vec<f32> = (0..SIDE * SIDE).map(height).collect();
    let corner = |i: u32| v((i % SIDE) as f32 - 10., heights[i as usize] + 2., (i / SIDE) as f32 - 20.);
    let points: Vec<Vec3> = (0..SIDE * SIDE).map(corner).collect();
    let cells = (0..SIDE * SIDE).filter(|i| i % SIDE < SIDE - 1 && i / SIDE < SIDE - 1);
    let corners: Vec<u32> = cells.flat_map(|a| [a, a + SIDE, a + 1, a + 1, a + SIDE, a + SIDE + 1]).collect();
    let place = Transform3D::new(Basis::IDENTITY, v(10., 2., 0.));
    let grid = build([("ground", Piece::heights(place, Vec2::splat(40.), SIDE, heights.clone()))]);
    let mesh = build([("ground", Piece::triangles(&points, &corners))]);
    let (from, to) = (v(-5., 2.5, -15.), v(25., 2.5, -15.));
    let path = grid.path(from, to).unwrap();
    assert_eq!(path.stops, mesh.path(from, to).unwrap().stops);
    assert!(path.length() > 38., "around the ridge: {}", path.length());
    let (small, large) = (save(&grid).len(), save(&mesh).len());
    let corner = (SIDE * SIDE) as usize;
    assert!(small < corner * 6 && large < corner * 15, "{small} letters and {large} for {corner} corners");
    let (whole, _): (NavMesh, _) = load(&save(&mesh)).unwrap();
    assert!(whole.pieces() == mesh.pieces() && state_hash(&whole) == state_hash(&mesh));
    let (again, _): (NavMesh, _) = load(&save(&grid)).unwrap();
    assert_eq!((state_hash(&again), again.path(from, to)), (state_hash(&grid), Some(path).ok_or(NoPath::NoGoal)));
    // A copy in memory is as good, and is not the same thing.
    let (mut copy, _) = copy_with(&grid, Reader::tolerant()).unwrap();
    assert_eq!((state_hash(&copy), copy.path(from, to)), (state_hash(&again), again.path(from, to)));
    copy.set_area_cost("ground", 2.);
    assert_ne!(state_hash(&copy), state_hash(&grid));
}

#[test]
fn an_empty_mesh_is_the_same_after_a_save() {
    let (read, _): (NavMesh, _) = load(&save(&NavMesh::default())).unwrap();
    assert_eq!(state_hash(&read), state_hash(&NavMesh::default()));
}

#[test]
fn a_teleporter_is_shorter_than_the_straight_line() {
    let mut mesh = build([("floor", floor(0., 0., 60., 60., 0.))]);
    mesh.put_link("portal", Link::new(v(5., 0., 10.), v(55., 0., 50.)).cost(1.)).unwrap();
    let path = mesh.path(v(5., 0., 5.), v(55., 0., 55.)).unwrap();
    assert_eq!(path.stops[1].link.as_deref(), Some("portal"));
}

#[test]
fn areas_have_a_price() {
    let areas = |mud: f32| NavSettings { areas: [("mud".to_owned(), mud)].into(), ..NavSettings::default() };
    let pieces = || {
        let mud = Piece::zone(Aabb::new(v(10., -1., 0.), v(10., 2., 24.)), "mud");
        [("floor", floor(0., 0., 30., 30., 0.)), ("mud", mud)]
    };
    let (from, to) = (v(5., 0., 12.), v(25., 0., 12.));
    // Straight through costs 10 + 10 * mud, and around it about 33 metres.
    let through = NavMesh::build(areas(1.5), pieces()).unwrap().path(from, to).unwrap();
    near(through.length(), 20., 0.05);
    let mut mesh = NavMesh::build(areas(5.), pieces()).unwrap();
    let around = mesh.path(from, to).unwrap();
    assert!(around.length() > 30. && around.points().any(|p| p.z > 23.9), "{around:?}");
    mesh.set_area_cost("mud", f32::INFINITY);
    assert!(mesh.path(from, to).unwrap().length() > 30.);
    assert_eq!(mesh.path(from, v(15., 0., 12.)), Err(NoPath::Forbidden));
    // For somebody with boots it is like the rest.
    let boots = Costs::from([("mud".to_owned(), 1.)]);
    near(mesh.path_for(from, to, &boots).unwrap().length(), 20., 0.05);
}

#[test]
fn the_shortest_way_counts_only_metres_and_knows_its_limits() {
    let mud = Piece::zone(Aabb::new(v(10., -1., 0.), v(10., 2., 24.)), "mud");
    let mut mesh = build([("floor", floor(0., 0., 30., 30., 0.)), ("mud", mud)]);
    let (from, to) = (v(5., 0., 12.), v(25., 0., 12.));
    for cost in [50., f32::INFINITY] {
        mesh.set_area_cost("mud", cost);
        assert!(mesh.path(from, to).unwrap().length() > 30.);
        near(mesh.shortest(from, to, 25., 1000).unwrap().length(), 20., 0.05);
        assert_eq!(mesh.shortest(from, to, 19., 1000), None);
        assert_eq!(mesh.shortest(from, to, 25., 1), None);
    }
    assert_eq!(mesh.shortest(from, v(60., 0., 12.), 100., 1000), None);
}

/// Rooms with doors, a hill and pillars, over many tiles.
fn level(random: &mut Random, lowest: f64) -> Vec<(String, Piece)> {
    let mut pieces = vec![("floor".to_owned(), floor(0., 0., 60., 50., 0.))];
    for i in 0..random.whole(5, 40) {
        let (x, z) = (random.range(0., 56.) as f32, random.range(0., 46.) as f32);
        let (wide, deep) = if random.chance(0.5) { (0.5, 8.) } else { (7., 0.7) };
        pieces.push((format!("wall {i}"), block(x, 0., z, x + wide, random.range(lowest, 4.) as f32, z + deep)));
    }
    pieces.push(("hill".to_owned(), ramp(20., 20., 26., 30., 0., 3.)));
    pieces.push(("roof".to_owned(), floor(26., 20., 40., 30., 3.)));
    pieces
}

#[test]
fn a_changed_mesh_is_like_a_new_one() {
    let mut random = Random::new(4);
    for _ in 0..6 {
        let pieces = level(&mut random, 0.2);
        let mut mesh = NavMesh::build(NavSettings::default(), pieces.clone()).unwrap();
        for step in 0..8 {
            if step % 2 == 0 {
                let name = &random.pick(&pieces[1..]).unwrap().0;
                mesh.remove(name);
            } else {
                // Also outside of what is there, which moves all tiles.
                let (x, z) = (random.range(-30., 80.) as f32, random.range(-30., 70.) as f32);
                mesh.put("new", floor(x, z, x + 9., z + 12., 0.2).area("new")).unwrap();
            }
            let new = NavMesh::build(NavSettings::default(), mesh.pieces().clone()).unwrap();
            assert_eq!(new.polygon_count(), mesh.polygon_count());
            for _ in 0..30 {
                let [from, to] = [(); 2].map(|()| v(random.range(0., 60.) as f32, 0., random.range(0., 50.) as f32));
                assert_eq!(mesh.path(from, to), new.path(from, to));
            }
        }
        let again = load::<NavMesh>(&save(&mesh)).unwrap().0;
        assert_eq!(again, mesh);
        assert_eq!(state_hash(&again), state_hash(&mesh));
    }
}

#[test]
fn a_change_that_is_refused_changes_nothing() {
    let mut mesh = build([("floor", floor(0., 0., 10., 10., 0.)), ("wall", block(4., 0., 0., 5., 3., 8.))]);
    let (before, hash) = (mesh.clone(), state_hash(&mesh));
    let stray = floor(1e8, 0., 1e8 + 100., 10., 0.);
    let changes = [("wall", None), ("new", Some(floor(10., 0., 20., 10., 0.))), ("floor", Some(stray.clone()))];
    for changes in [changes.to_vec(), vec![("floor", None), ("floor", Some(stray))]] {
        mesh.put_all(changes).unwrap_err();
        assert!(mesh == before && state_hash(&mesh) == hash);
    }
    // The next change starts from the ground as it was.
    let wall = || block(6., 0., 0., 7., 3., 8.);
    mesh.put("wall", wall()).unwrap();
    let fresh = build([("floor", floor(0., 0., 10., 10., 0.)), ("wall", wall())]);
    assert_eq!(mesh.pieces(), fresh.pieces());
    assert_eq!(mesh.overlay().lines, fresh.overlay().lines);
}

/// Copies share their tiles. Each goes its own way next to one that was loaded and shares nothing.
#[test]
fn copies_never_see_the_changes_of_each_other() {
    let mut random = Random::new(9);
    let alone = |mesh: &NavMesh| load::<NavMesh>(&save(mesh)).unwrap().0;
    let place = |random: &mut Random| v(random.range(0., 60.) as f32, 0., random.range(0., 50.) as f32);
    for _ in 0..3 {
        let pieces = level(&mut random, 0.2);
        let first = NavMesh::build(NavSettings::default(), pieces.clone()).unwrap();
        let mut all: Vec<_> = (0..4).map(|_| (first.clone(), alone(&first))).collect();
        for _ in 0..24 {
            let one = random.whole(0, 3) as usize;
            let (kind, name) = (random.whole(0, 6), random.pick(&pieces[1..]).unwrap().0.clone());
            // At times outside of what is there, which moves all tiles, and at times with new areas.
            let (x, z) = (random.range(-20., 70.) as f32, random.range(-20., 60.) as f32);
            let area = *random.pick(&["a", "ground", "z"]).unwrap();
            let link = Link::new(place(&mut random), place(&mut random)).area(area);
            let change = |mesh: &mut NavMesh| match kind {
                0 => drop(mesh.remove(&name)),
                1 | 2 => mesh.put(area, floor(x, z, x + 9., z + 12., 0.2).area(area)).unwrap(),
                3 => mesh.put_link("link", link.clone()).unwrap(),
                4 => drop(mesh.open_link("link", x > 20.)),
                5 => mesh.set_area_cost(area, 1. + x.abs()),
                _ => {}
            };
            change(&mut all[one].0);
            change(&mut all[one].1);
            if kind == 6 {
                // Go back to what another one is now.
                let other = all[random.whole(0, 3) as usize].0.clone();
                all[one] = (other.clone(), alone(&other));
            }
            let ends = [(); 8].map(|()| (place(&mut random), place(&mut random)));
            for (shared, alone) in &all {
                assert_eq!(state_hash(shared), state_hash(alone));
                assert_eq!((shared.polygon_count(), shared.shapes()), (alone.polygon_count(), alone.shapes()));
                for (from, to) in ends {
                    assert_eq!(shared.path(from, to), alone.path(from, to));
                }
            }
        }
        assert!(all.iter().all(|(shared, alone)| save(shared) == save(alone)));
        assert_eq!(first.shapes(), NavMesh::build(NavSettings::default(), pieces).unwrap().shapes());
    }
}

/// The mesh of a random level against a walk in small steps, and against the shortest way on a fine grid.
#[test]
fn paths_stay_on_the_ground_and_are_short() {
    let mut random = Random::new(9);
    let mut ratios = Vec::new();
    for round in 0..30 {
        // No wall is low enough to step on.
        let pieces: Vec<_> =
            level(&mut random, 0.5).into_iter().filter(|(name, _)| name != "hill" && name != "roof").collect();
        let mesh = NavMesh::build(NavSettings::default(), pieces).unwrap();
        // Open cells are those whose middle is on the mesh.
        let mut grid = Grid::new(300, 250).with_cell_size(0.2).with_radius(0.);
        for cell in grid.cells().collect::<Vec<_>>() {
            let at = grid.center(cell);
            let point = v(at.x, 0., at.y);
            let on = mesh.nearest_within(point, 0.3).is_some_and(|p| (p.x - at.x).hypot(p.z - at.y) < 0.02);
            if !on {
                grid.block(cell);
            }
        }
        for _ in 0..40 {
            let [from, to] = [(); 2].map(|()| v(random.range(0., 60.) as f32, 0., random.range(0., 50.) as f32));
            if mesh.reachable(from, to).is_err() {
                assert!(mesh.path(from, to).is_err());
                continue;
            }
            let path = mesh.path(from, to).unwrap_or_else(|e| panic!("round {round}: {from:?} {to:?} {e}"));
            if path.stops[0].at.y > 0.1 || path.stops[path.stops.len() - 1].at.y > 0.1 {
                continue;
            }
            for leg in path.stops.windows(2) {
                let steps = (leg[0].at.distance_to(leg[1].at) / 0.1).ceil().max(1.);
                for i in 0..=steps as i32 {
                    let at = leg[0].at.lerp(leg[1].at, f64::from(i) / steps);
                    let on = mesh.nearest_within(at, 0.6).unwrap_or_else(|| panic!("round {round}: {at:?} is off"));
                    let off = f64::from((on.x - at.x).hypot(on.z - at.z));
                    assert!(off < 0.01, "round {round}: {at:?} is {off} beside the mesh");
                }
            }
            let ends = [&path.stops[0], &path.stops[path.stops.len() - 1]];
            let cells = ends.map(|stop| grid.cell_at(agentengine_core::Vec2::new(stop.at.x, stop.at.z)));
            let Ok(slow) = grid.path(cells[0], cells[1]) else { continue };
            if path.length() < 5. {
                continue;
            }
            // A smooth path on a fine grid is close to the best one, from either side.
            let points: Vec<_> = grid.smooth(&slow).iter().map(|c| grid.center(*c)).collect();
            let best: f64 = points.windows(2).map(|leg| leg[0].distance_to(leg[1])).sum();
            ratios.push(path.length() / best);
        }
    }
    ratios.sort_by(f64::total_cmp);
    let count = ratios.len();
    let (mean, worst) = (ratios.iter().sum::<f64>() / count as f64, ratios[count - 1]);
    println!(
        "{count} paths, {mean:.4} of the grid on average, 95 of 100 below {:.4}, {worst:.4} at worst",
        ratios[count * 95 / 100]
    );
    assert!(count > 1000 && mean < 1. && ratios[count * 95 / 100] < 1.01 && worst < 1.04);
}

/// Ways that were found together against the same ones alone, also over links in one direction.
#[test]
fn a_group_finds_ways_as_short_as_each_alone() {
    let mut random = Random::new(4);
    let (mut compared, mut links, mut work) = (0, 0, [0, 0]);
    for round in 0..40 {
        let mut mesh = NavMesh::build(NavSettings::default(), level(&mut random, 0.5)).unwrap();
        let place = |random: &mut Random| v(random.range(0., 60.) as f32, 0., random.range(0., 50.) as f32);
        for i in 0..round % 4 {
            let (from, to) = (mesh.nearest(place(&mut random)), mesh.nearest(place(&mut random)));
            if let (Some(from), Some(to)) = (from, to) {
                let cost = random.range(0.5, 20.) as f32;
                let _ = mesh.put_link(&format!("jump {i}"), Link::new(from, to).one_way().cost(cost));
            }
        }
        let cost = |path: &Path| -> f64 {
            let legs = path.stops.windows(2).map(|leg| match &leg[0].link {
                Some(name) => f64::from(Ground::link(&mesh, name).unwrap().cost.unwrap()),
                None => leg[0].at.distance_to(leg[1].at),
            });
            legs.sum()
        };
        let goal = place(&mut random);
        // Some stand at the same place, and some at the goal.
        let mut from: Vec<_> = (0..40).map(|_| (place(&mut random), 0.4)).collect();
        from.extend([from[0], (goal, 0.4), from[1]]);
        let together = mesh.find_paths(&from, goal, &Costs::new(), u32::MAX);
        assert_eq!(together.len(), from.len());
        for ((from, radius), (path, looked)) in from.iter().zip(&together) {
            work[0] += looked;
            let alone = mesh.find_path(*from, goal, *radius, &Costs::new(), &mut work[1]);
            let (path, alone) = match (path, &alone) {
                (Ok(path), Ok(alone)) => (path, alone),
                (path, alone) => {
                    assert_eq!(path.as_ref().err(), alone.as_ref().err());
                    continue;
                }
            };
            let (a, b) = (cost(path), cost(alone));
            assert!((a - b).abs() < 0.03 + b * 1e-4, "round {round}: {a} and {b}\n{path:?}\n{alone:?}");
            let ends = |path: &Path| [path.stops[0].at, path.stops[path.stops.len() - 1].at];
            assert_eq!(ends(path), ends(alone), "round {round}");
            assert!(path.stops.windows(2).all(|leg| leg[0].link.is_some() || mesh.is_clear(leg[0].at, leg[1].at, 0.)));
            compared += 1;
            links += path.stops.iter().filter(|stop| stop.link.is_some()).count();
        }
        // It ends where it was told to, and what it found until then is the same.
        let few = mesh.find_paths(&from, goal, &Costs::new(), 100);
        assert!(!few.is_empty() && few[..] == together[..few.len()]);
    }
    assert!(compared > 1000 && links > 50 && work[0] < work[1], "{compared} ways, {links} links, {work:?} places");
}

/// Two who stand a hair beside each other, with the corners of two forbidden areas between them.
#[test]
fn a_group_gets_no_way_through_where_two_walls_touch() {
    let mut settings = NavSettings::default();
    settings.areas.insert("lava".into(), f32::INFINITY);
    let lava = |x: f32| Piece::zone(Aabb::new(v(x, -0.5, x), v(10., 1., 10.)), "lava");
    let pieces = [("floor", block(0., -1., 0., 40., 0., 40.)), ("a", lava(10.)), ("b", lava(20.))];
    let mesh = NavMesh::build(settings, pieces).unwrap();
    let (from, goal) = ([v(20.001, 0., 19.999), v(19.999, 0., 20.001)], v(25., 0., 15.));
    let ways = mesh.find_paths(&from.map(|from| (from, 0.4)), goal, &Costs::new(), u32::MAX);
    for (from, (way, _)) in from.iter().zip(&ways) {
        near(way.as_ref().unwrap().length(), mesh.path(*from, goal).unwrap().length(), 0.01);
    }
    assert!(ways[1].0.as_ref().unwrap().length() > 30.);
}

/// Walkers are often pushed against a corner, and there every angle is a matter of rounding.
#[test]
fn a_path_can_begin_and_end_beside_any_corner() {
    let mut random = Random::new(12);
    for round in 0..6 {
        let mesh = NavMesh::build(NavSettings::default(), level(&mut random, 0.5)).unwrap();
        let mut corners: Vec<Vec3> = mesh.overlay().lines.iter().map(|line| line.from - v(0., 0.05, 0.)).collect();
        random.shuffle(&mut corners);
        for pair in corners.chunks_exact(2).take(400) {
            let small = [0., 0.0005, 0.004, 0.013, 0.05][random.whole(0, 4) as usize];
            let ends = [pair[0], pair[1]].map(|corner| {
                let to = random.direction2() * small;
                corner + v(to.x, 0., to.y)
            });
            let (there, back) = (mesh.path(ends[0], ends[1]), mesh.path(ends[1], ends[0]));
            assert_eq!(there.is_ok(), mesh.reachable(ends[0], ends[1]).is_ok(), "round {round}: {ends:?} {there:?}");
            if let (Ok(there), Ok(back)) = (there, back) {
                near(there.length(), back.length(), 0.1);
            }
        }
    }
}

#[test]
fn random_points_cover_what_can_be_reached() {
    let mesh = build([("a", floor(0., 0., 10., 10., 0.)), ("b", floor(15., 0., 25., 10., 0.))]);
    let mut random = Random::new(7);
    let points: Vec<_> =
        (0..400).map(|_| mesh.random_point(v(2., 0., 2.), f32::INFINITY, &mut random).unwrap()).collect();
    assert!(points.iter().all(|p| p.x < 10.));
    let mean = points.iter().copied().sum::<Vec3>() / 400.;
    near(mean.x(), 5., 0.4);
    near(mean.z(), 5., 0.4);
    let close = |p: Vec3| p.distance_to(v(2., 0., 2.)) <= 1.5;
    assert!((0..100).all(|_| close(mesh.random_point(v(2., 0., 2.), 1.5, &mut random).unwrap())));
}

#[test]
fn a_mistake_is_told_with_its_name() {
    let fault = |settings: NavSettings, piece: Piece| NavMesh::build(settings, [("level", piece)]).unwrap_err();
    let plain = NavSettings::default;
    let down = Piece::triangles(&[v(0., 0., 0.), v(9., 0., 9.), v(0., 0., 9.)], &[0, 1, 2]);
    assert!(fault(plain(), down.clone()).fix.contains("two_sided"));
    assert!(NavMesh::build(plain(), [("level", down.two_sided())]).is_ok());
    let wrong = Piece::triangles(&[v(0., 0., 0.)], &[0, 1, 2]);
    assert!(fault(plain(), wrong).cause.contains("piece `level`: index 1"));
    let nan = Piece::triangles(&[v(0., f32::NAN, 0.)], &[0, 0, 0]);
    assert!(fault(plain(), nan).cause.contains("not finite"));
    let far = Piece::triangles(&[v(0., 0., 0.), v(0., 0., 1e6), v(1e6, 0., 0.)], &[0, 1, 2]);
    assert!(fault(plain(), far).cause.contains("`level` reaches 1000000 metres away"));
    assert!(fault(NavSettings { step: 1.8, ..plain() }, floor(0., 0., 9., 9., 0.)).fix.contains("below 1.8"));
    assert!(fault(NavSettings { cell: Some(1.), ..plain() }, floor(0., 0., 9., 9., 0.)).fix.contains("at most 0.4"));
}

#[test]
fn agents_see_a_mesh_without_its_triangles() {
    let mut mesh = build([("floor", floor(0., 0., 10., 10., 0.)), ("top", floor(3., 3., 7., 7., 5.))]);
    mesh.put_link("lift", Link::new(v(1., 0., 1.), v(5., 5., 5.))).unwrap();
    let find = |mesh: &NavMesh, path: &str| agentengine_reflect::find(mesh, path).unwrap()[0].1.clone();
    assert_eq!(find(&mesh, "pieces/floor/triangles"), 2);
    write(&mut mesh, "links/lift/open", "false").unwrap();
    assert_eq!(mesh.path(v(2., 0., 2.), v(5., 5., 5.)), Err(NoPath::Islands));
    write(&mut mesh, "settings/areas/mud", "3").unwrap();
    assert_eq!(mesh.settings().areas["mud"], 3.);
    assert!(write(&mut mesh, "polygons", "3").unwrap_err().fix.contains("links/..."));
    // What is refused leaves no trace, and what is not named stays.
    let before = state_hash(&mesh);
    assert!(write(&mut mesh, "links/lift/open", "5").is_err());
    assert_eq!(state_hash(&mesh), before);
    write(&mut mesh, "", r#"{"links": {}}"#).unwrap();
    assert_eq!(
        (find(&mesh, "links"), find(&mesh, "pieces/floor/triangles")),
        (agentengine_reflect::json!({}), 2.into())
    );
}

/// A new area moves the numbers of the others, but only in the copy that gets it.
#[test]
fn a_new_area_in_a_copy_changes_no_other() {
    let mud = Piece::zone(Aabb::new(v(10., -1., 0.), v(10., 2., 24.)), "z");
    let settings = NavSettings { areas: [("z".to_owned(), 5.)].into(), ..NavSettings::default() };
    let first = NavMesh::build(settings, [("floor", floor(0., 0., 30., 30., 0.)), ("mud", mud)]).unwrap();
    let way = |mesh: &NavMesh| mesh.path(v(5., 0., 12.), v(25., 0., 12.));
    let before = way(&first);
    let mut copy = first.clone();
    copy.put("a", Piece::zone(Aabb::new(v(1., -1., 1.), v(1., 2., 1.)), "a")).unwrap();
    assert_eq!((way(&first), way(&copy)), (before.clone(), before));
}
