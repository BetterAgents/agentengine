use super::*;

#[test]
fn overlapping_grids_keep_their_own_share_of_sunlight() -> Result<()> {
    for soft in [false, true] {
        changing_cover(false, soft)?;
    }
    Ok(())
}

#[test]
fn a_stationary_blocker_keeps_its_grids_while_cover_changes() -> Result<()> {
    for soft in [false, true] {
        changing_cover(true, soft)?;
    }
    Ok(())
}

fn changing_cover(live: bool, soft: bool) -> Result<()> {
    let mut stage = Stage::new()?;
    let files = Files::default();
    stage.renderer.keep_probes(Some(Box::new(files.clone())));
    let mut scene = Scene::new();
    scene.add(block([-4., -0.2, -3.], [4., 0., 3.], white())?);
    // The finer grid wins at a point shared by both. Its 64 probes still come last in the report.
    let broad = ProbeGrid { center: Vec3::new(1., 1., 0.), size: Vec3::new(4., 2., 4.), spacing: 1. };
    let fine = ProbeGrid { center: Vec3::new(-1., 2., 0.), size: Vec3::splat(2.), spacing: 0.5 };
    let grids = Some(Arc::new(Probes { grids: vec![broad, fine], ..Default::default() }));
    let mut v = view([2., 1.2, 0.2], [2., 0., 0.], 0., grids);
    let env = &mut v.environment;
    env.ambient = Color::rgb(0., 1., 0.);
    env.ambient_energy = 0.25;
    env.probe_suns = vec![Vec3::new(-1., 1., -1.), Vec3::new(1., 1., -1.)];
    // Both lights split their energy equally between the prepared directions. Separate the channels
    // so that a change to the sky or the other fill is visible even after several bounces.
    let pose = Transform3D::IDENTITY.looking_at(Vec3::new(0., -1., 1.), Vec3::UP).into();
    let sun = Directional { pose, color: Color::RED, ..Default::default() };
    env.sun = Some(if soft { Directional { energy: 0., ..sun } } else { sun });
    env.fill = Some(if soft {
        Directional { layers: 0, ..sun }
    } else {
        Directional { color: Color::rgb(0., 0., 1.), ..sun }
    });
    if live {
        let basis = agentengine_core::Basis::from_axis_angle(Vec3::UP, 0.4);
        let place = Transform3D { basis, origin: Vec3::new(0., 0.75, 0.) }.into();
        env.blockers = Some(Arc::new(vec![Blocker { key: 17, place, half: [0.1, 0.7, 0.45], color: [0.; 3] }]));
    }
    let layer = |height, shade| Cover { height, shade, amount: 1., size: 64., ..Default::default() };
    stage.renderer.load(&stage.gpu, &scene, &v)?;
    v.environment.cover = Some(layer(2., 1.));
    stage.renderer.load(&stage.gpu, &scene, &v)?;
    stage.renderer.finish_loading();
    let made = stage.gpu.pipelines_made();
    v.environment.cover = None;
    let clear = stage.draw(&scene, &v)?;
    let first = stage.report();
    let saved = files.0.lock().unwrap().clone();
    assert_eq!(saved.len(), 1);
    assert_eq!((first.bakes, first.points, first.lamps), (1, 96, 2));
    let values = |report: &ProbeReport| {
        let (low, high) = report.probes.split_at(32);
        [low, high].map(|grid| grid.iter().filter_map(|p| p.light).fold(Vec3::ZERO, |sum, light| sum + light))
    };
    let original = values(&first);
    for full in original {
        assert!(full.x > 0. && full.y > 0.);
        assert_eq!(full.z > 0., !soft);
    }
    let mut updates = first.updates;
    let mut draw = |cover, change, expected: [f32; 2]| -> Result<_> {
        v.environment.cover = cover;
        let image = stage.draw(&scene, &v)?;
        let report = stage.report();
        assert_eq!(stage.gpu.pipelines_made(), made);
        assert_eq!((report.bakes, report.lit, report.lamps, report.points), (1, first.lit, 2, 96));
        assert_eq!(report.blockers, usize::from(live));
        updates += u64::from(live && change);
        assert_eq!((report.updates, report.changed), (updates, live && change));
        for ((light, full), fraction) in values(&report).into_iter().zip(original).zip(expected) {
            assert!((light.x / full.x - fraction).abs() < 0.02, "{light:?} of {full:?}, wanted {fraction}");
            assert_eq!((light.y, light.z), (full.y, full.z));
        }
        Ok(image)
    };
    assert_eq!(draw(Some(Cover::default()), false, [1.; 2])?, clear);
    assert_eq!(draw(Some(layer(2., 0.)), false, [1.; 2])?, clear);
    // At two metres the cloud is above the entire broad grid and exactly half the fine grid.
    let split = draw(Some(layer(2., 1.)), true, [0., 0.5])?;
    assert_eq!(draw(Some(layer(2., 1.)), false, [0., 0.5])?, split);
    draw(Some(layer(4., 0.5)), true, [0.5; 2])?;
    let full = draw(Some(layer(4., 1.)), true, [0.; 2])?;
    // A different cloud height with the same mean in each grid needs no live update.
    assert_eq!(draw(Some(layer(5., 1.)), false, [0.; 2])?, full);
    // Move one layer at a time. Expected means use a regular 16 by 16 by 16 sampling of each box.
    let wind = |a, b| Some(Cover { amount: 0.5, size: 128., seed: 13, offset: [[a, 0.], [b, 0.]], ..layer(4., 0.75) });
    let start = draw(wind(0., 0.), true, [0.25; 2])?;
    let windy = draw(wind(44., 0.), true, [0.579, 0.621])?;
    draw(wind(44., 40.), true, [0.254, 0.257])?;
    assert_eq!(draw(wind(0., 0.), true, [0.25; 2])?, start);
    assert_eq!(draw(None, true, [1.; 2])?, clear);
    assert_eq!(draw(None, false, [1.; 2])?, clear);
    assert!(*files.0.lock().unwrap() == saved);
    // A file saved under a clear sky must work under a moving cloud on the very first picture.
    let mut again = Stage::new()?;
    again.renderer.keep_probes(Some(Box::new(files)));
    v.environment.cover = wind(44., 0.);
    assert_eq!(again.draw(&scene, &v)?, windy);
    let after = again.report();
    assert_eq!((after.bakes, after.lit), (0, 0));
    Ok(())
}
