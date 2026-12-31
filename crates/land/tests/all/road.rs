use agentengine_core::{Vec2, Vec3};
use agentengine_land::{Field, Landform, Paint, PathLine, Placed, Road, Stamp, Terrain};
use agentengine_reflect::{Reflect, StateHash, Value, parse};

#[test]
fn an_existing_path_keeps_its_hash_paint_and_collision_heights() {
    let path = Placed::still(Stamp::Path {
        points: vec![Vec2::new(-6., -7.), Vec2::new(1., -3.), Vec2::new(4., 7.)],
        width: 2.5,
        soft: 1.25,
        depth: 0.5,
        paint: Paint::Path,
    });
    let mut hash = StateHash::new();
    path.hash_state(&mut hash);
    let source = hash.finish();
    let terrain = Terrain {
        kind: Landform::Flat,
        height: 0.,
        rough: 0.,
        size: Vec2::splat(16.),
        cell: 0.5,
        ..Terrain::default()
    };
    let mut field = Field::new(&terrain, None).unwrap();
    field.stamp(&[path]);
    let mut samples = StateHash::new();
    for (y, paint) in field.heights.iter().zip(&field.paint) {
        samples.word(u64::from(y.to_bits()));
        samples.word(u64::from(u32::from_le_bytes(*paint)));
    }
    let at = field.spot(1., -3.).unwrap();
    assert_eq!((at.height, at.normal, at.paint[0]), (-0.5, Vec3::UP, 1.));
    assert_eq!(source, 12_506_917_482_084_874_987);
    assert_eq!(samples.finish(), 10_217_937_026_624_945_391);
}

fn straight() -> Road {
    Road {
        points: vec![Vec2::new(-6., -3.), Vec2::new(6., -3.)],
        widths: vec![1., 4.],
        depth: 0.5,
        soft: 0.25,
        ..Road::default()
    }
}

#[test]
fn signed_offsets_and_round_ends_follow_the_changing_width() {
    let road = straight();
    let line = road.line().unwrap();
    assert_eq!(line.length(), 12.);
    assert_eq!(line.at(-0.5).at, road.points[0]);
    assert_eq!(line.at(14.).at, road.points[1]);
    let halfway = line.at(6.);
    assert_eq!((halfway.at, halfway.width, halfway.tangent), (Vec2::new(0., -3.), 2.5, Vec2::RIGHT));
    for side in [-1.25, 1.25] {
        let found = line.nearest(halfway.offset(side));
        assert_eq!(found.lateral, side as f32);
        assert_eq!((found.distance, found.clearance()), (1.25, 0.));
    }
    let end = line.nearest(Vec2::new(9., -3.));
    assert_eq!((end.distance, end.lateral, end.clearance()), (3., 0., 1.));
}

#[test]
fn the_grade_changes_the_collision_triangles_at_the_same_width_even_after_turning() {
    let road = straight();
    let line = road.line().unwrap();
    for cell in [0.125, 0.25, 0.5] {
        let terrain =
            Terrain { kind: Landform::Flat, rough: 0., height: 0., size: Vec2::splat(16.), cell, ..Terrain::default() };
        for turned in [false, true] {
            let mut field = Field::new(&terrain, None).unwrap();
            let mut placed = Placed::still(Stamp::Road(road.clone()));
            if turned {
                placed.at = [1., 0.];
                placed.turn = [0., 1.];
            }
            field.stamp(&[placed]);
            assert_eq!((field.low, field.high), (-0.5, 0.));
            for (x, depth) in [(-4., 0.), (4., 0.5)] {
                let p = Vec2::new(x, -2.);
                let near = line.nearest(p);
                let (x, z) = if turned { (1. + p.y, -p.x) } else { (p.x, p.y) };
                let spot = field.spot(x.into(), z.into()).unwrap();
                assert_eq!(near.clearance() <= 0., depth > 0.);
                assert_eq!(spot.height, -depth);
                assert_eq!(field.height(x.into(), z.into()), Some(-f64::from(depth)));
            }
            // Four corners bound the actual two collision triangles here.
            let (x, z) = if turned { (-2., -3.1) } else { (3.1, -3.) };
            let hit = field.surface(x, z).unwrap();
            assert_eq!((hit.height, hit.normal, hit.paint[0]), (-0.5, Vec3::UP, 1.));
        }
    }
}

#[test]
fn the_boardwalk_in_the_guide_uses_one_line_for_texels_contact_and_placement() {
    let text = include_str!("../../Road.md").split("```toml").nth(1).unwrap().split("```").next().unwrap();
    let scene: Value = agentengine_core::table::parse("road.toml", text).unwrap();
    let land: Terrain = parse(&scene["entities"]["land"]["terrain"]).unwrap();
    let Stamp::Road(road) = &land.stamps[0] else { unreachable!() };
    let line = road.line().unwrap();
    let mut field = Field::new(&land, None).unwrap();
    // The bend is symmetric about a collision grid boundary.
    let centre = line.at(line.length() * 0.5);
    assert_eq!(centre.at, road.points[2]);
    assert_eq!(centre.offset(1.).y, 0.);
    field.stamp(&[Placed::still(land.stamps[0].clone())]);
    for (&p, &w) in road.points.iter().zip(&road.widths) {
        let found = line.nearest(p);
        assert!(found.distance < 1e-6 && (found.width - w).abs() < 1e-6);
        let bed = field.spot(p.x.into(), p.y.into()).unwrap();
        assert_eq!((bed.height, bed.paint[1]), (-road.depth, 1.));
    }
    let strip = line.strip(|_| 0.25).unwrap();
    assert_eq!(strip.positions.len(), strip.uv.len());
    assert_eq!(strip.triangles.len() + 2, strip.positions.len());
    assert_eq!(strip, road.line().unwrap().strip(|_| 0.25).unwrap());
    for (pair, uv) in strip.positions.chunks_exact(2).zip(strip.uv.chunks_exact(2)) {
        let centre = (pair[0] + pair[1]) * 0.5;
        let p = line.nearest(Vec2::new(centre.x, centre.z));
        assert!(p.distance < 1e-5 && (p.along - f64::from(uv[0].y)).abs() < 1e-5);
        assert!((p.tangent.length() - 1.).abs() < 1e-5);
        assert!((f64::from(p.width) - pair[0].distance_to(pair[1])).abs() < 1e-5);
        assert!((uv[1].x - uv[0].x - p.width).abs() < 1e-5);
    }
    for triangle in &strip.triangles {
        let [a, b, c] = triangle.map(|i| strip.positions[i as usize]);
        assert!((b - a).cross(c - a).y > 0.);
        assert_eq!((a.y, b.y, c.y), (0.25, 0.25, 0.25));
    }
    for i in 0..=16 {
        let post = line.at(f64::from(i) * 1.5);
        let right = post.offset(f64::from(post.width) * 0.5 - 0.08);
        assert!(line.nearest(right).clearance() < 0.);
    }
}

#[test]
fn crossings_take_the_earlier_arm_and_folds_and_bad_input_have_fixes() {
    let points = [[-4., -4.], [0., 0.], [4., 4.], [-4., 4.], [0., 0.], [4., -4.]].map(|[x, z]| Vec2::new(x, z));
    let crossing = PathLine::new(&points, &[1.; 6]).unwrap();
    let at = crossing.nearest(Vec2::ZERO);
    assert!(at.distance == 0. && at.along < 8. && at.tangent.y > 0.);
    let elbow = PathLine::new(&[Vec2::ZERO, Vec2::RIGHT, Vec2::ONE], &[8.; 3]).unwrap();
    assert!(elbow.strip(|_| 0.).unwrap_err().fix.contains("narrow"));
    assert!(elbow.strip(|_| f32::NAN).is_err());
    for points in [[Vec2::ZERO, Vec2::ZERO], [Vec2::ZERO, Vec2::splat(f32::NAN)], [Vec2::ZERO, Vec2::splat(4096.)]] {
        assert!(!PathLine::new(&points, &[2., 2.]).unwrap_err().fix.is_empty());
    }
    let mut bad = straight();
    bad.widths.pop();
    let fault = parse::<Stamp>(&Stamp::Road(bad).to_save()).unwrap_err();
    assert!(fault.cause.contains("road") && fault.fix.contains("width"));
}
