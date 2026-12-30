use super::*;

#[test]
fn overlapping_grids_keep_their_own_share_of_sunlight() -> Result<()> {
    agentengine_testkit::at_night!();
    for soft in [false, true] {
        changing_cover(false, soft)?;
    }
    Ok(())
}

#[test]
fn a_stationary_blocker_keeps_its_grids_while_cover_changes() -> Result<()> {
    agentengine_testkit::at_night!();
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
    let to_sun = [0., 0.5f64.sqrt(), -0.5f64.sqrt()];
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
    // Move one layer at a time. Expect the mean of a regular 16 by 16 by 16 sampling of each box.
    let wind = |a, b| Cover { amount: 0.5, size: 128., seed: 13, offset: [[a, 0.], [b, 0.]], ..layer(4., 0.75) };
    let means = |cover: Cover| {
        [broad, fine].map(|grid| {
            let cell = |i: usize| (i % 16) as f64 / 16. + 1. / 32. - 0.5;
            let points = (0..4096).map(|i| {
                let [x, y, z] = [cell(i), cell(i / 16), cell(i / 256)];
                let [middle, size] = [grid.center, grid.size].map(|v| v.to_array().map(f64::from));
                cover.sunlight([middle[0] + x * size[0], middle[1] + y * size[1], middle[2] + z * size[2]], to_sun)
            });
            points.sum::<f32>() / 4096.
        })
    };
    let [still, first, both] = [wind(0., 80.), wind(96., 80.), wind(96., 0.)];
    assert!(means(still)[1] < 0.3 && means(first)[1] > means(first)[0] + 0.15 && means(both)[1] > 0.95);
    let start = draw(Some(still), true, means(still))?;
    let windy = draw(Some(first), true, means(first))?;
    draw(Some(both), true, means(both))?;
    assert_eq!(draw(Some(still), true, means(still))?, start);
    assert_eq!(draw(None, true, [1.; 2])?, clear);
    assert_eq!(draw(None, false, [1.; 2])?, clear);
    // One second at 6 m/s as the soft side of a cloud goes over. Most ticks change the light by less than can be seen.
    let edge = |far: f64| Cover { size: 600., height: 300., ..wind(far, far * 0.5) };
    let light = |far| edge(far).sunlight([0.; 3], to_sun);
    let start =
        (0..1200).map(f64::from).find(|far| (0.08..0.12).contains(&(light(*far) - light(far + 6.)).abs())).unwrap();
    // A card may round the filtered cloud to 1/255. That moves the direct sun by up to 3 % at once, which is no fault of
    // the light. So compare the floor in the sun with the exact sunlight there. Nothing filters what the probes give.
    let floor: Vec<_> = (0..clear.len()).step_by(89).filter_map(|i| Some((i, on_floor(&v, i)?))).collect();
    assert!(floor.len() > 200);
    let red = |image: &[[u8; 3]], i: usize| Color::rgb(f64::from(image[i][0]) / 255., 0., 0.).srgb_to_linear().r;
    let mut last = None::<(Vec<[u8; 3]>, f32)>;
    for tick in 0..=60 {
        let cover = edge(start + f64::from(tick) / 10.);
        v.environment.cover = Some(cover);
        let image = stage.draw(&scene, &v)?;
        for ((light, all), mean) in values(&stage.report()).into_iter().zip(original).zip(means(cover)) {
            let share = light.x / all.x;
            assert!((share - mean).abs() < 0.005, "the probes have {share} of the sun at tick {tick}, wanted {mean}");
        }
        for (i, at) in floor.iter().filter(|_| !soft) {
            let (share, exact) = (red(&image, *i) / red(&clear, *i), cover.sunlight(*at, to_sun));
            assert!((share - exact).abs() < 0.03, "{at:?} has {share} of the sun at tick {tick}, wanted {exact}");
        }
        let now = cover.sunlight([0.; 3], to_sun);
        if let Some((last, before)) = last.replace((image.clone(), now)) {
            assert!((now - before).abs() < 0.004, "the sun goes from {before} to {now} at tick {tick}");
            let pairs = last.as_flattened().iter().zip(image.as_flattened());
            let step = pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(!soft || step <= 2, "a step of {step} at tick {tick}");
        } else {
            updates = stage.report().updates;
        }
    }
    let relit = stage.report().updates - updates;
    assert!(if live { (10..=45).contains(&relit) } else { relit == 0 }, "{relit} of 60 pictures lit the probes again");
    assert!(*files.0.lock().unwrap() == saved);
    // A file saved under a clear sky must work under a moving cloud on the very first picture.
    let mut again = Stage::new()?;
    again.renderer.keep_probes(Some(Box::new(files)));
    v.environment.cover = Some(first);
    assert_eq!(again.draw(&scene, &v)?, windy);
    let after = again.report();
    assert_eq!((after.bakes, after.lit), (0, 0));
    Ok(())
}

/// Where this pixel sees the floor.
fn on_floor(v: &View, pixel: usize) -> Option<[f64; 3]> {
    let Projection::Perspective { fov_y } = v.projection else { return None };
    let [w, h] = SIZE.map(f64::from);
    let [x, y] = [pixel % SIZE[0] as usize, pixel / SIZE[0] as usize].map(|n| n as f64 + 0.5);
    let scale = (fov_y.to_radians() / 2.).tan() / (h / 2.);
    let [from, to] = [v.camera.origin, v.camera.apply([(x - w / 2.) * scale, (h / 2. - y) * scale, -1.])];
    let t = from[1] / (from[1] - to[1]);
    let at = [0, 1, 2].map(|i| from[i] + (to[i] - from[i]) * t);
    (t > 0. && at[0].abs() < 4. && at[2].abs() < 3.).then_some(at)
}
